//! Builds the pinned whisper.cpp v1.9.3 inference libraries (Whisper and
//! Parakeet) and the small C shim used by `engine.rs`.
//!
//! The source archive is downloaded once into `target/whispercpp-prebuilt`,
//! checked against a pinned SHA-256 digest, and compiled with CMake. Set
//! `WHISPER_CPP_SOURCE_DIR` to an already extracted whisper.cpp v1.9.3 tree
//! for air-gapped builds.

use std::env;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

const VERSION: &str = "v1.9.3";
const ARCHIVE_URL: &str = "https://github.com/ggml-org/whisper.cpp/archive/refs/tags/v1.9.3.zip";
const ARCHIVE_SHA256: &str = "41648f6c238fef1b8035224a7b4cfdecbbc18f7acd4d98978013c2e1993d53d6";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=c_shim/ansa_asr_shim.cpp");
    println!("cargo:rerun-if-env-changed=WHISPER_CPP_SOURCE_DIR");
    println!("cargo:rerun-if-env-changed=HF_ENDPOINT");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let source = locate_source();
    let build_dir = build_whisper(&source);

    let stdout = env::var("OUT_DIR").expect("OUT_DIR");
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .file("c_shim/ansa_asr_shim.cpp")
        .include(source.join("include"))
        .include(source.join("ggml").join("include"))
        .include(source.join("ggml").join("src"))
        .out_dir(Path::new(&stdout).join("shim"))
        .compile("ansa_asr_shim");

    for library in ["whisper", "parakeet", "ggml", "ggml-cpu", "ggml-base"] {
        let directory = find_library_directory(&build_dir, library).unwrap_or_else(|| {
            panic!(
                "whisper.cpp build finished but no static library for `{library}` was found under {}",
                build_dir.display()
            )
        });
        println!("cargo:rustc-link-search=native={}", directory.display());
        println!("cargo:rustc-link-lib=static={library}");
    }

    match target_os.as_str() {
        "windows" => {
            println!("cargo:rustc-link-lib=dylib=advapi32");
        }
        "linux" | "android" => {
            println!("cargo:rustc-link-lib=dylib=stdc++");
            println!("cargo:rustc-link-lib=dylib=m");
            println!("cargo:rustc-link-lib=dylib=pthread");
            println!("cargo:rustc-link-lib=dylib=dl");
        }
        "macos" | "ios" => {
            println!("cargo:rustc-link-lib=dylib=c++");
        }
        _ => {}
    }
}

fn cache_root() -> PathBuf {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    out_dir
        .ancestors()
        .find(|path| path.file_name().is_some_and(|name| name == "target"))
        .map_or_else(
            || out_dir.join("whispercpp-prebuilt"),
            |target| target.join("whispercpp-prebuilt"),
        )
        .join(VERSION)
}

fn locate_source() -> PathBuf {
    if let Some(path) = env::var_os("WHISPER_CPP_SOURCE_DIR") {
        let path = PathBuf::from(path);
        if path.join("CMakeLists.txt").is_file()
            && path.join("include").join("parakeet.h").is_file()
        {
            return path;
        }
        panic!(
            "WHISPER_CPP_SOURCE_DIR does not point at an extracted whisper.cpp {VERSION} source tree: {}",
            path.display()
        );
    }

    let root = cache_root();
    let source = root.join("src");
    if source.join("CMakeLists.txt").is_file()
        && source.join("include").join("parakeet.h").is_file()
    {
        return source;
    }

    let archive = root.join("whisper.cpp-v1.9.3.zip");
    if !archive.is_file() {
        let _ = fs::create_dir_all(&root);
        download_archive(&archive).unwrap_or_else(|error| {
            panic!(
                "could not download whisper.cpp {VERSION} from {ARCHIVE_URL}: {error}\n\
                 Set WHISPER_CPP_SOURCE_DIR to an extracted whisper.cpp {VERSION} source tree for offline builds."
            )
        });
    }
    verify_archive(&archive).unwrap_or_else(|error| panic!("{error}"));
    extract_source(&archive, &source).unwrap_or_else(|error| {
        panic!(
            "could not extract {} into {}: {error}",
            archive.display(),
            source.display()
        )
    });
    source
}

fn download_archive(destination: &Path) -> Result<(), String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(20))
        .timeout_read(std::time::Duration::from_secs(120))
        .build();
    let response = agent
        .get(ARCHIVE_URL)
        .call()
        .map_err(|error| error.to_string())?;
    let mut reader = response.into_reader();
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    let temporary = destination.with_extension("zip.part");
    fs::write(&temporary, &bytes).map_err(|error| error.to_string())?;
    fs::rename(&temporary, destination).map_err(|error| error.to_string())
}

fn verify_archive(path: &Path) -> Result<(), String> {
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if digest != ARCHIVE_SHA256 {
        let _ = fs::remove_file(path);
        return Err(format!(
            "whisper.cpp source archive failed its SHA-256 check (got {digest}) and was removed"
        ));
    }
    Ok(())
}

fn extract_source(archive_path: &Path, source: &Path) -> io::Result<()> {
    let temporary = source.with_extension("extracting");
    if temporary.exists() {
        fs::remove_dir_all(&temporary)?;
    }
    fs::create_dir_all(&temporary)?;
    let file = File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let prefix = format!("whisper.cpp-{}/", VERSION.trim_start_matches('v'));
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let name = entry
            .name()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
            .into_owned();
        let Some(relative) = name.strip_prefix(&prefix) else {
            continue;
        };
        if relative.is_empty() {
            continue;
        }
        let relative_path = Path::new(relative);
        if relative_path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        }) {
            continue;
        }
        let destination = temporary.join(relative_path);
        if entry.is_dir() {
            fs::create_dir_all(&destination)?;
            continue;
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = File::create(&destination)?;
        io::copy(&mut entry, &mut output)?;
    }
    if source.exists() {
        fs::remove_dir_all(source)?;
    }
    fs::rename(&temporary, source)?;
    Ok(())
}

fn resolve_cmake() -> PathBuf {
    if let Some(explicit) = env::var_os("CMAKE") {
        return PathBuf::from(explicit);
    }
    if Command::new("cmake")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
    {
        return PathBuf::from("cmake");
    }
    if cfg!(windows) {
        let mut candidates = Vec::new();
        let roots = [
            env::var_os("ProgramFiles"),
            env::var_os("ProgramFiles(x86)"),
        ];
        for root in roots.into_iter().flatten() {
            for edition in ["BuildTools", "Community", "Professional", "Enterprise"] {
                candidates.push(
                    PathBuf::from(&root)
                        .join("Microsoft Visual Studio")
                        .join("2022")
                        .join(edition)
                        .join("Common7")
                        .join("IDE")
                        .join("CommonExtensions")
                        .join("Microsoft")
                        .join("CMake")
                        .join("CMake")
                        .join("bin")
                        .join("cmake.exe"),
                );
            }
            candidates.push(
                PathBuf::from(&root)
                    .join("CMake")
                    .join("bin")
                    .join("cmake.exe"),
            );
        }
        for candidate in candidates {
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    panic!(
        "CMake 3.16 or newer is required to build whisper.cpp for local dictation. \
         Install CMake and put it on PATH, or set the CMAKE environment variable."
    );
}

fn run_command(command: &mut Command, description: &str) -> String {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("failed to start {description}: {error}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        panic!(
            "{description} failed with {}\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
            output.status
        );
    }
    format!("{stdout}\n{stderr}")
}

fn build_whisper(source: &Path) -> PathBuf {
    let cmake = resolve_cmake();
    let target = env::var("TARGET").unwrap_or_else(|_| "native".to_owned());
    let build_dir = cache_root().join(format!("build-{target}"));
    if !build_dir.join("CMakeCache.txt").is_file() {
        let mut configure = Command::new(&cmake);
        configure
            .arg("-S")
            .arg(source)
            .arg("-B")
            .arg(&build_dir)
            .arg("-DCMAKE_BUILD_TYPE=Release")
            .arg("-DBUILD_SHARED_LIBS=OFF")
            .arg("-DWHISPER_BUILD_TESTS=OFF")
            .arg("-DWHISPER_BUILD_EXAMPLES=OFF")
            .arg("-DWHISPER_BUILD_SERVER=OFF")
            .arg("-DWHISPER_CURL=OFF")
            .arg("-DGGML_NATIVE=OFF")
            .arg("-DGGML_OPENMP=OFF")
            .arg("-DGGML_CCACHE=OFF");
        if target.contains("apple") {
            configure.arg("-DGGML_METAL=OFF");
        }
        run_command(
            &mut configure,
            &format!("CMake configure for whisper.cpp at {}", build_dir.display()),
        );
    }

    let mut build = Command::new(&cmake);
    build
        .arg("--build")
        .arg(&build_dir)
        .arg("--config")
        .arg("Release")
        .arg("--target")
        .arg("whisper")
        .arg("parakeet")
        .arg("--parallel");
    run_command(
        &mut build,
        &format!("CMake build for whisper.cpp at {}", build_dir.display()),
    );
    build_dir
}

fn find_library_directory(root: &Path, library: &str) -> Option<PathBuf> {
    let file_name = if cfg!(target_os = "windows") {
        format!("{library}.lib")
    } else {
        format!("lib{library}.a")
    };
    let mut matches = Vec::new();
    collect_library_paths(root, &file_name, &mut matches);
    matches.sort();
    // Prefer a Release directory when CMake used a multi-configuration generator.
    matches
        .iter()
        .find(|path| path.to_string_lossy().contains("Release"))
        .or_else(|| matches.first())
        .and_then(|path| path.parent().map(Path::to_path_buf))
}

fn collect_library_paths(directory: &Path, file_name: &str, matches: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_library_paths(&path, file_name, matches);
        } else if path.file_name().is_some_and(|name| name == file_name) {
            matches.push(path);
        }
    }
}
