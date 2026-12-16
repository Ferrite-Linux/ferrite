# Incremental, atomic updates

Installed machines follow the signed registry image. In Osmium, open Updates and check
for changes. From a terminal run `ferrite update`, then `ferrite restart` after saving
your work. No installer is needed. The download reuses available OCI layers. Each new
layer is downloaded whole. The system switches deployments at restart and keeps the
previous deployment for rollback.

## Publishing

- Push to main or manually run **build** on main with the ISO option off to publish
  just the system update. Both native builds, smoke tests, Rust checks and signing
  still gate the stable channel.
- To publish a stable release without installers, bump the workspace and system
  versions, add `docs/release-VERSION.md` and push a commit to main containing
  `[update only]`. The workflow creates the tag and release after signing. Do
  not push a separate tag or include the `[build from tag]` marker in that commit.
- A version tag publishes the update first. By default a downstream job pulls the
  published index by digest, builds both ISOs and attaches them to a GitHub Release.
  Set the repository variable `BUILD_RELEASE_ISOS` to `false` to skip both the ISO
  and GitHub Release jobs on tag pushes. Manual ISO builds still work.
- A failed installer job does not undo an update already published. Rerun failed
  jobs to retry against the same manifest. A new manual run rebuilds the image.
- Preview tags containing `-preview.` stay on the preview channel.

The default branch caches an OCI archive of the Fedora runtime per architecture.
Changing the Fedora version, runtime recipe or boot theme invalidates it. Keep new
runtime inputs in the workflow cache key. Nightly builds bypass the cache to pick
up Fedora changes. An empty or evicted cache triggers a full runtime build. A cold
build or a kernel update can therefore produce a large download. A tag can reuse
the default branch cache but cannot populate that branch's cache.

Each Ferrite executable has a separate layer and a fixed file timestamp. Changes
to shared libraries, toolchains or version strings may affect many binaries. This
is layer reuse, not a byte-level patch. The first update from 0.5.1 changes the
layer layout and can be larger than subsequent desktop-only updates.

## Fedora applications

Osmium and `dnf install` use rpm-ostree. They keep RPMs in a new deployment even
when they also apply the change live. The background package cache timer runs
after boot and every six hours on connections NetworkManager considers unmetered.
It refreshes metadata subject to repository expiry. Package payloads and the
deployment still need to be prepared when you install an app.

If an app change or rollback is already pending, Ferrite boots it first. An
already downloaded system update may need a second `ferrite restart`. Use the
Ferrite commands for this behaviour. A manual bootc switch or reset bypasses it.

Before making another change, inspect `rpm-ostree status`, `ferrite packages`
and `ferrite packages --previous`. The latter compares RPM requests in the
booted and previous deployment of the same OS, ignoring pending changes. Requests
may disappear after intentional removal or when packages move into the base.
Verify actual installation with `rpm -q NAME`. For example, to request missing
Fedora applications together, run `ferrite install blender audacity kdenlive`.
Use the original RPM for a local package. Check `flatpak list --app` separately.
