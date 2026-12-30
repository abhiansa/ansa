# Roadmap

Ansa is in active development. This roadmap is ordered by what is next, not by
what is most fun. Dates are deliberately absent — there is no funded team, and a
missed date is worse than no date. Each item says what "done" means.

Nothing here claims more than the tests in this repository show.

## Now — active work

1. **Launcher experience parity.** Finish the current visual and interaction
   pass over launcher search, results, icons, actions and window presentation so
   the experience is consistent on every platform.
   Done means: the refreshed surfaces ship together with keyboard, focus and
   accessibility checks.

2. **Extension platform foundations.** Complete the next layer of extension UI,
   preferences, lifecycle behavior and host capabilities while keeping the same
   sandbox and review boundaries.
   Done means: extensions can use the new capabilities safely and existing
   official packages continue to work.

3. **Offline dictation.** Add on-device dictation as an optional capability with
   no cloud dependency.
   Done means: dictation works locally, follows the existing permission and
   privacy model, and has documented platform limits.

## Next — product depth

4. **Onboarding refresh.** Rework first-run setup so it introduces the full
   product, including optional AI and extensions, in a short, clear flow.
   Done means: new users reach a working launcher with their choices and can
   revisit setup later.

5. **Everyday launcher workflows.** Deepen the core launcher experience across
   discovery, productivity and system actions while keeping it keyboard-first
   and local by default.
   Done means: the workflows are complete enough to replace the separate tools
   they stand in for, with consistent behavior across Windows, macOS and Linux.

6. **AI and agent surfaces.** Expand the optional assistant experience, its
   local and remote integrations, and its context-aware actions without
   changing the off-by-default privacy boundary.
   Done means: the new surfaces have clear permission, data-handling and
   cross-platform acceptance.

7. **Extension ecosystem.** Provide a supported path for building, testing,
   publishing and managing community extensions on the same sandbox.
   Done means: a developer can take an extension from source to a reviewed
   package with documented compatibility and permission rules.

8. **Platform integration and accessibility.** Close remaining native gaps on
   Windows, macOS and Linux, including system integration, input and
   accessibility behavior.
   Done means: each platform has verified native acceptance for core journeys
   and documented limits where the OS constrains behavior.

## Later — release and resilience

9. **Distribution and updates.** Publish signed installers and a verified,
   opt-in update path with clear release channels.
   Done means: users can install, upgrade and recover without building from
   source, and signatures are verifiable.

10. **Portability and backup.** Make settings and personal data portable with
    optional encrypted backup and restore.
    Done means: users can move profiles or recover from backup without an
    account, and secrets are never included.

11. **Personal knowledge and organization.** Add local-first ways to capture and
    organize information within the launcher.
    Done means: the experience stays keyboard-first, local and consistent across
    platforms.

12. **Local insights.** Offer an optional, entirely on-device usage recap that
    respects privacy.
    Done means: it is off by default, clearly explained, and excludes sensitive
    content.

## Explicitly not planned

- An account system, sync service or cloud backend.
- Telemetry, analytics or crash reporting that leaves the machine by default.
- Raycast extension compatibility.
- A web or Electron build. The native renderer is the product.
- Mobile clients.

## How items leave this list

An item moves to "done" when the code and the tests agree and the evidence is
committed with the change.
An item is removed when it is rejected, with the reason recorded in an issue.
Suggestions that change this ordering are welcome as issues — say which item you
would move and why.
