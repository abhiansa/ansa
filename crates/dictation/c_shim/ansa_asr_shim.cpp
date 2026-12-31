#include "parakeet.h"
#include "whisper.h"

#include <cstdlib>
#include <cstring>
#include <mutex>
#include <string>

namespace {

void quiet_log_callback(ggml_log_level, const char *, void *) {}

void quiet_logs() {
  static std::once_flag once;
  std::call_once(once, [] { whisper_log_set(quiet_log_callback, nullptr); });
}

char *copy_string(const std::string &value) {
  char *out = static_cast<char *>(std::malloc(value.size() + 1));
  if (!out) return nullptr;
  std::memcpy(out, value.c_str(), value.size() + 1);
  return out;
}

bool has_text(const char *value) { return value && value[0] != '\0'; }

} // namespace

extern "C" {

// Returns 0 on success, 1 if the model could not be loaded, 2 if inference
// failed, and 3 for invalid arguments.
int ansa_whisper_transcribe(const char *model_path, const float *samples,
                            int n_samples, const char *language,
                            const char *initial_prompt, char **out_text,
                            char **out_language) {
  if (out_text) *out_text = nullptr;
  if (out_language) *out_language = nullptr;
  if (!has_text(model_path) || !samples || n_samples <= 0) return 3;
  quiet_logs();

  whisper_context_params context_params = whisper_context_default_params();
  context_params.use_gpu = false;
  whisper_context *ctx =
      whisper_init_from_file_with_params(model_path, context_params);
  if (!ctx) return 1;

  whisper_full_params params =
      whisper_full_default_params(WHISPER_SAMPLING_BEAM_SEARCH);
  params.language = has_text(language) ? language : "auto";
  params.initial_prompt = has_text(initial_prompt) ? initial_prompt : nullptr;
  params.no_context = true;

  const int rc = whisper_full(ctx, params, samples, n_samples);
  if (rc != 0) {
    whisper_free(ctx);
    return 2;
  }

  std::string text;
  const int segments = whisper_full_n_segments(ctx);
  for (int i = 0; i < segments; ++i) {
    const char *segment = whisper_full_get_segment_text(ctx, i);
    if (segment) text += segment;
  }
  if (out_text) *out_text = copy_string(text);
  if (out_language) {
    const char *language_name =
        whisper_lang_str(whisper_full_lang_id(ctx));
    *out_language = copy_string(language_name ? language_name : "");
  }
  whisper_free(ctx);
  return 0;
}

// Parakeet does not expose a detected-language field; callers treat the
// returned language as empty. Return codes match ansa_whisper_transcribe.
int ansa_parakeet_transcribe(const char *model_path, const float *samples,
                             int n_samples, char **out_text,
                             char **out_language) {
  if (out_text) *out_text = nullptr;
  if (out_language) *out_language = nullptr;
  if (!has_text(model_path) || !samples || n_samples <= 0) return 3;
  quiet_logs();

  parakeet_context_params context_params = parakeet_context_default_params();
  context_params.use_gpu = false;
  parakeet_context *ctx =
      parakeet_init_from_file_with_params(model_path, context_params);
  if (!ctx) return 1;

  parakeet_full_params params =
      parakeet_full_default_params(PARAKEET_SAMPLING_GREEDY);
  params.no_context = true;

  const int rc = parakeet_full(ctx, params, samples, n_samples);
  if (rc != 0) {
    parakeet_free(ctx);
    return 2;
  }

  std::string text;
  const int segments = parakeet_full_n_segments(ctx);
  for (int i = 0; i < segments; ++i) {
    const char *segment = parakeet_full_get_segment_text(ctx, i);
    if (segment) text += segment;
  }
  if (out_text) *out_text = copy_string(text);
  if (out_language) *out_language = copy_string("");
  parakeet_free(ctx);
  return 0;
}

void ansa_asr_free_string(char *value) { std::free(value); }

} // extern "C"
