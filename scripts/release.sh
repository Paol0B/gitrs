#!/bin/sh
# Builds and publishes a release locally, without CI minutes:
#   1. the amd64 and arm64 images (arm64 through QEMU: podman needs qemu-user-static; or natively,
#      from HEAD, on the ssh host named by ARM64_HOST, which needs podman),
#   2. the multi-arch image on GHCR as <version> and latest,
#   3. a GitHub release with the static binaries and SHA256SUMS.
# Needs podman and gh, logged in with the `write:packages` scope.
#   [ARM64_HOST=host] scripts/release.sh v1.0.2 [notes.md]        (run from the repository root, on main)
set -eu
tag=$1
notes=${2:-}
version=${tag#v}
repo=${REPO:-$(gh repo view --json nameWithOwner --jq .nameWithOwner)}
image=ghcr.io/$(echo "$repo" | tr '[:upper:]' '[:lower:]')
[ "$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)" = "$version" ] || { echo "Cargo.toml is not at $version" >&2; exit 1; }

out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
for arch in amd64 arm64; do
  if [ "$arch" = arm64 ] && [ -n "${ARM64_HOST:-}" ]; then
    # The build log goes to stderr: stdout carries the image back. Host network: bridged build
    # containers may not reach the builder's DNS servers.
    git archive HEAD | ssh "$ARM64_HOST" "d=\$(mktemp -d) && trap 'rm -rf \$d' EXIT && tar -x -C \$d && podman build --network host -t $image:$version-arm64 \$d >&2 && podman save $image:$version-arm64" | podman load
  else
    podman build --platform "linux/$arch" -t "$image:$version-$arch" .
  fi
  id=$(podman create --platform "linux/$arch" "$image:$version-$arch")
  podman cp "$id:/usr/local/bin/gitrs" "$out/gitrs-$version-linux-$arch"
  podman rm "$id" > /dev/null
done
(cd "$out" && sha256sum gitrs-* > SHA256SUMS)

gh auth token | podman login ghcr.io -u "$(gh api user --jq .login)" --password-stdin
podman manifest rm "$image:$version" > /dev/null 2>&1 || true
podman manifest create --annotation org.opencontainers.image.source="https://github.com/$repo" "$image:$version" "$image:$version-amd64" "$image:$version-arm64"
podman manifest push --all --format oci "$image:$version" "docker://$image:$version"
podman manifest push --all --format oci "$image:$version" "docker://$image:latest"

if [ -n "$notes" ]; then
  gh release create "$tag" --repo "$repo" --target main --title "gitrs $version" --notes-file "$notes" "$out"/*
else
  gh release create "$tag" --repo "$repo" --target main --title "gitrs $version" --generate-notes "$out"/*
fi
