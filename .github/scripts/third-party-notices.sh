#!/usr/bin/env bash
# Writes the notices file that goes into a download: the name, version,
# license and source of every crate compiled into the binary for one target,
# followed by the license files that the crate itself ships.
#
# It reads the crates from Cargo's own folder, so `cargo build` or
# `cargo fetch` has to run first. Nothing a crate contains is run or
# evaluated; its files are only copied.
#
# Usage: third-party-notices.sh TARGET FEATURES OUTPUT_FILE
#   FEATURES  the Cargo features the program was built with, as given to
#             `cargo build --features`, so that the list is of that build

set -euo pipefail

usage="usage: third-party-notices.sh TARGET FEATURES OUTPUT_FILE"
target=${1:?$usage}
features=${2?$usage}
out=${3:?$usage}

cargo_home=${CARGO_HOME:-$HOME/.cargo}
# On Windows the folder is written C:\..., which this shell cannot search.
if command -v cygpath > /dev/null; then
    cargo_home=$(cygpath -u "$cargo_home")
fi
registry=("$cargo_home"/registry/src/*/)

# Crates that publish no license file of their own. They are listed with their
# license and their source only. All are under MIT, Apache-2.0 or Zlib, by
# their own choice of any one, and those texts are in the file many times
# over. The second line is the family that reaches Apple's frameworks, which
# only a macOS build has. A crate that is not named here and has no license
# file stops the build, so that someone looks at it.
without_file=" dasp_sample lofty lofty_attr ogg_pager
    block2 dispatch2 objc2 objc2-audio-toolbox objc2-core-audio objc2-core-audio-types
    objc2-core-foundation objc2-encode objc2-foundation "
without_file=" $(echo $without_file) "
[[ -d ${registry[0]} ]] || {
    echo "::error::No crate sources in ${registry[0]}. Build first."
    exit 1
}

{
    echo "Ampline includes the following software. Each part is listed with its"
    echo "license, and with the license files it is distributed with."

    # Without color: a colored line has escape codes around the mark for a repeated crate,
    # which the `sed` below would then not remove.
    cargo tree --color never --locked --features "$features" --target "$target" --edges normal \
            --prefix none --format '{p}|{l}|{r}' |
        sed 's/ (\*)$//' | grep -v '^ampline v' | sort -u |
        while IFS='|' read -r package license source; do
            name=${package%% *}
            version=${package#* v}
            version=${version%% *}
            dir="${registry[0]}$name-$version"
            # A crate from the registry whose folder is not there would be listed by name
            # only, with none of its license text.
            if [[ ! -d $dir ]]; then
                echo "::error::The sources of $name $version are not in ${registry[0]}." >&2
                exit 1
            fi

            printf '\n\n==== %s %s\nLicense: %s\nSource: %s\n\n' "$name" "$version" "$license" "$source"

            found=false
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

            if [[ $found == false ]]; then
                if [[ -z $license ]]; then
                    echo "::error::$name $version has neither a license file nor a license field." >&2
                    exit 1
                fi
                if [[ $without_file != *" $name "* ]]; then
                    echo "::error::$name $version ($license) ships no license file. Look at its license, then add it to the list in this script." >&2
                    exit 1
                fi
                echo "No license file in this crate. Its license is named above."
            fi
        done
} > "$out"

# `-a`: one byte that is not text in a license file must not make grep treat the whole file as
# binary and print nothing.
count=$(grep -ac '^==== ' "$out")
bytes=$(wc -c < "$out")
echo "Notices for $count crates, $bytes bytes."

problem() {
    echo "::error::$1"
    exit 1
}

# What a file that was put together wrongly looks like.
[[ $count -ge 100 ]] || problem "Only $count crates in the notices file."
[[ $bytes -ge 1000000 ]] || problem "The notices file has $bytes bytes: the license texts are missing."
repeated=$(grep -a '^==== ' "$out" | sort | uniq -d)
[[ -z $repeated ]] || problem "Listed more than once: $(echo "$repeated" | tr '\n' ' ')"
if grep -aq $'\x1b' "$out"; then
    problem "The notices file has terminal escape codes in it."
fi
