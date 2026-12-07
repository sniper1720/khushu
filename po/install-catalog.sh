#!/bin/sh
set -eu

if [ "$#" -ne 3 ]; then
    echo "usage: $0 CATALOG DOMAIN RELATIVE_INSTALL_DIR" >&2
    exit 2
fi

catalog=$1
domain=$2
install_dir=$3

case "$domain" in
    khushu|gtk40|libadwaita) ;;
    *)
        echo "unsupported gettext domain: $domain" >&2
        exit 2
        ;;
esac

case "$install_dir" in
    '')
        echo "catalog install directory must not be empty" >&2
        exit 2
        ;;
    /*)
        echo "catalog install directory must be relative to the prefix: $install_dir" >&2
        exit 2
        ;;
esac

case "/$install_dir/" in
    */../*)
        echo "catalog install directory must not contain '..': $install_dir" >&2
        exit 2
        ;;
esac

destination="${MESON_INSTALL_DESTDIR_PREFIX:?}/$install_dir"
install -d -m 0755 -- "$destination"
install -m 0644 -- "$catalog" "$destination/$domain.mo"
