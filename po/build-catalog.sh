#!/bin/sh
set -eu

if [ "$#" -ne 5 ]; then
    echo "usage: $0 PO_FILE DOMAIN LANGUAGE OUTPUT_MO REQUIRE_MERGED" >&2
    exit 2
fi

po_file=$1
domain=$2
language=$3
output=$4
require_merged=$5

case "$domain" in
    khushu|gtk40|libadwaita) ;;
    *)
        echo "unsupported gettext domain: $domain" >&2
        exit 2
        ;;
esac

if ! command -v msgfmt >/dev/null 2>&1; then
    echo "msgfmt not found; install gettext" >&2
    exit 1
fi

mkdir -p "$(dirname "$output")"

if [ "$domain" = "khushu" ]; then
    msgfmt -c -o "$output" "$po_file"
    exit 0
fi

system_mo=
# Prefer the GNOME SDK catalog so Snap merges translations from the same runtime version.
if [ -n "${SNAPCRAFT_GNOME_SDK:-}" ]; then
    candidate="${SNAPCRAFT_GNOME_SDK%/}/usr/share/locale/$language/LC_MESSAGES/$domain.mo"
    if [ -f "$candidate" ]; then
        system_mo=$candidate
    fi
fi

if [ -z "$system_mo" ]; then
    for locale_dir in /usr/share/locale /app/share/locale; do
        candidate="$locale_dir/$language/LC_MESSAGES/$domain.mo"
        if [ -f "$candidate" ]; then
            system_mo=$candidate
            break
        fi
    done
fi

if [ -z "$system_mo" ] && [ -n "${SNAP:-}" ]; then
    candidate="$SNAP/usr/share/locale/$language/LC_MESSAGES/$domain.mo"
    if [ -f "$candidate" ]; then
        system_mo=$candidate
    fi
fi

if [ -z "$system_mo" ]; then
    if [ "$require_merged" = "1" ]; then
        echo "required system catalog missing for $domain/$language" >&2
        exit 1
    fi
    msgfmt -c -o "$output" "$po_file"
    exit 0
fi

if ! command -v msgunfmt >/dev/null 2>&1 || ! command -v msgcat >/dev/null 2>&1; then
    if [ "$require_merged" = "1" ]; then
        echo "msgunfmt and msgcat are required to merge $domain/$language" >&2
        exit 1
    fi
    msgfmt -c -o "$output" "$po_file"
    exit 0
fi

temporary_dir=$(mktemp -d "${output}.tmp.XXXXXX")
trap 'rm -rf "$temporary_dir"' 0 HUP INT TERM

merge_or_fall_back() {
    if [ "$require_merged" = "1" ]; then
        echo "$1" >&2
        exit 1
    fi
    echo "warning: $1; using $po_file" >&2
    msgfmt -c -o "$output" "$po_file"
    exit 0
}

if ! msgunfmt "$system_mo" -o "$temporary_dir/system.po"; then
    merge_or_fall_back "failed to read the system catalog for $domain/$language"
fi
# Keep Khushu's translations first; the platform catalog fills missing messages.
if ! msgcat --use-first "$po_file" "$temporary_dir/system.po" -o "$temporary_dir/merged.po"; then
    merge_or_fall_back "failed to merge the catalogs for $domain/$language"
fi

if [ "$require_merged" = "1" ]; then
    for message_id in _Cancel _Select; do
        if ! grep -Fqx "msgid \"$message_id\"" "$temporary_dir/merged.po"; then
            echo "merged $domain/$language catalog is missing $message_id" >&2
            exit 1
        fi
    done
fi

if ! msgfmt -c -o "$output" "$temporary_dir/merged.po"; then
    merge_or_fall_back "failed to compile the merged catalog for $domain/$language"
fi
