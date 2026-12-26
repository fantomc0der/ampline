#!/usr/bin/env bash
# Writes the notices file that goes into a download: the name, version,
# license and source of every crate compiled into the binary for one target,
# followed by the license files that the crate itself ships.
#
# It reads the crates from Cargo's own folder, so `cargo build` or
# `cargo fetch` has to run first. Nothing a crate contains is run or
# evaluated; its files are only copied.
#
# Usage: third-party-notices.sh TARGET OUTPUT_FILE

set -euo pipefail

target=${1:?usage: third-party-notices.sh TARGET OUTPUT_FILE}
out=${2:?usage: third-party-notices.sh TARGET OUTPUT_FILE}

cargo_home=${CARGO_HOME:-$HOME/.cargo}
# On Windows the folder is written C:\..., which this shell cannot search.
if command -v cygpath > /dev/null; then
    cargo_home=$(cygpath -u "$cargo_home")
fi
registry=("$cargo_home"/registry/src/*/)
[[ -d ${registry[0]} ]] || {
    echo "::error::No crate sources in ${registry[0]}. Build first."
    exit 1
}

{
    echo "Ampline includes the following software. Each part is listed with its"
    echo "license, and with the license files it is distributed with."

    cargo tree --locked --features opus --target "$target" --edges normal --prefix none \
            --format '{p}|{l}|{r}' |
        sed 's/ (\*)$//' | grep -v '^ampline v' | sort -u |
        while IFS='|' read -r package license source; do
            name=${package%% *}
            version=${package#* v}
            version=${version%% *}
            dir="${registry[0]}$name-$version"

            printf '\n\n==== %s %s\nLicense: %s\nSource: %s\n\n' "$name" "$version" "$license" "$source"

            found=false
            if [[ -d $dir ]]; then
                for file in "$dir"/*; do
                    [[ -f $file ]] || continue
                    case "$(basename "$file" | tr '[:upper:]' '[:lower:]')" in
                        license* | licence* | copying* | notice* | copyright* | unlicense*)
                            cat "$file"
                            echo
                            found=true
                            ;;
                    esac
                done
            fi

            if [[ $found == false && -z $license ]]; then
                echo "::error::$name $version has neither a license file nor a license field." >&2
                exit 1
            fi
        done
} > "$out"

count=$(grep -c '^==== ' "$out")
echo "Notices for $count crates, $(wc -c < "$out") bytes."
# Far fewer than usual means the list of crates was not read properly.
[[ $count -ge 100 ]] || {
    echo "::error::Only $count crates in the notices file."
    exit 1
}
