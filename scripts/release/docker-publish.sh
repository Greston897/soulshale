#!/usr/bin/env bash
# Publishes a release's Docker image from the OCI archive the release workflow's docker job
# built (`docker buildx build --output type=oci`, every platform in one image index). skopeo
# pushes it byte for byte (--preserve-digests), so the version tag gets the digest of the
# archive's image index and a check can tell this very image from another one.
#
#   docker-publish.sh digest <archive>
#       prints the digest of the archive's image index
#   docker-publish.sh check <archive> <repository> <tags>
#       fails when the version tag (the first of the comma-separated tags) already holds another
#       image: a published version tag never changes ("already published and stays as it is")
#   docker-publish.sh push <archive> <repository> <tags>
#       the check, then pushes every tag (the version tag first) and checks the pushed digest
#
# The version tag may already hold this archive's image: a re-run of the publishing job after a
# push that went through pushes the same image again. A repository on localhost: (the dry run's
# own registry) is used without TLS. Registry logins come from skopeo's or Docker's auth file.
set -euo pipefail

usage() { sed -n '2,16p' "$0" >&2; exit 2; }
[[ $# -ge 2 ]] || usage
cmd="$1" archive="$2"

digest() {
    tar -xOf "$archive" index.json \
        | jq -er 'if (.manifests | length) == 1 then .manifests[0].digest
                  else error("the archive must hold exactly one image index") end'
}

if [[ "$cmd" == digest ]]; then
    digest
    exit 0
fi
[[ $# -eq 4 && ( "$cmd" == check || "$cmd" == push ) ]] || usage
repository="$3"
IFS=, read -r -a tags <<< "$4"
version="${tags[0]:?no tags}"
want="$(digest)"
tls=()
[[ "$repository" == localhost:* ]] && tls=(--tls-verify=false)

# The digest the version tag holds, or nothing when the tag does not exist. Asked again after an
# answer that is neither a manifest nor "not found" (a network or registry hiccup).
published() {
    local raw out wait
    raw="$(mktemp)"
    for wait in 10 30 60 0; do
        if out="$(skopeo inspect --raw "${tls[@]}" "docker://$repository:$version" 2>&1 > "$raw")"; then
            echo "sha256:$(sha256sum < "$raw" | cut -d' ' -f1)"
            rm -f "$raw"
            return 0
        fi
        if grep -qiE 'manifest unknown|not found' <<< "$out"; then
            rm -f "$raw"
            return 0
        fi
        echo "$out" >&2
        [[ "$wait" == 0 ]] || { echo "trying again in $wait s" >&2; sleep "$wait"; }
    done
    rm -f "$raw"
    echo "::error::could not check $repository:$version" >&2
    return 1
}

check() {
    local have
    have="$(published)"
    if [[ -z "$have" ]]; then
        echo "$repository:$version is not published yet (image $want)"
    elif [[ "$have" == "$want" ]]; then
        echo "$repository:$version already holds this image ($want): pushed by this run before"
    else
        echo "::error::$repository:$version is already published ($have, this run built $want) and stays as it is."
        return 1
    fi
}

check
[[ "$cmd" == push ]] || exit 0

dest_tls=()
[[ ${#tls[@]} -eq 0 ]] || dest_tls=(--dest-tls-verify=false)
for tag in "${tags[@]}"; do
    echo "pushing $repository:$tag"
    skopeo copy --all --preserve-digests --retry-times 3 "${dest_tls[@]}" \
        "oci-archive:$archive" "docker://$repository:$tag"
done
have="$(published)"
[[ "$have" == "$want" ]] || { echo "::error::$repository:$version holds $have after the push, not $want" >&2; exit 1; }
echo "pushed $repository ($want): ${tags[*]}"
