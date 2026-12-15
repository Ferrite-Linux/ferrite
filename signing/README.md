# Image signing

CI signs every published image with cosign (`COSIGN_PRIVATE_KEY` and
`COSIGN_PASSWORD` repository secrets; the public half is
`etc/pki/containers/ferrite.pub`). These files go into the image only when CI
signs it (`--build-arg SIGNED=1`): with them, an image of
`ghcr.io/ferrite-linux` without the signature isn't pulled, so an unsigned
image carrying them would stop every system from updating.

- `etc/containers/policy.json`: Ferrite's images need the signature; anything
  else is accepted as before. The default is `reject` because
  `ostree-image-signed:` refuses to work with an `insecureAcceptAnything`
  default.
- `etc/containers/registries.d/ferrite.yaml`: signatures are stored next to
  the images on GHCR.

Installed systems move to the signed origin with their next update
(`crates/ferrite-cli/src/image_update.rs`, `signed_origin`).
