i18n.gettext('khushu', preset: 'glib', args: [
  '--keyword=tr:1',
  '--keyword=tr_with_args:1',
])

if get_option('extra_translations')
  sh = find_program('sh')
  # The catalog scripts call these from PATH. Find them here so a missing
  # gettext tool fails at configure time, not mid-build.
  find_program('msgfmt')
  if get_option('require_merged_translations')
    find_program('msgunfmt')
    find_program('msgcat')
  endif
  catalog_builder_script = files('build-catalog.sh')
  catalog_installer_script = files('install-catalog.sh')

  foreach lang : khushu_langs.keys()
    foreach domain : ['gtk40', 'libadwaita']
      po_file = files('@0@.@1@.po'.format(domain, lang))
      require_merged = get_option('require_merged_translations') and domain == 'gtk40'

      catalog_target = custom_target(
        '@0@.@1@.mo'.format(domain, lang),
        input: [po_file, catalog_builder_script],
        output: '@0@.@1@.mo'.format(domain, lang),
        command: [
          sh, catalog_builder_script, po_file, domain, lang, '@OUTPUT@',
          require_merged ? '1' : '0',
        ],
        install: false,
        build_by_default: true,
      )

      meson.add_install_script(
        sh, catalog_installer_script, catalog_target, domain,
        get_option('extra_translations_dir') / lang / 'LC_MESSAGES',
      )
    endforeach
  endforeach
endif
