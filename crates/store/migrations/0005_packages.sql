-- New category "packages" (oe_core::category::PACKAGE_EXTS): reclassify existing rows, which
-- incremental scans would leave alone. `ext` is stored in lowercase.
UPDATE files SET category = 'packages' WHERE ext IN (
  'exe', 'msi', 'msix', 'msixbundle', 'appx', 'appxbundle', 'msp', 'msu', 'cab',
  'dmg', 'pkg', 'mpkg', 'xip',
  'deb', 'rpm', 'snap', 'flatpak', 'flatpakref', 'appimage',
  'apk', 'apks', 'xapk', 'aab', 'ipa',
  'iso',
  'jar', 'war', 'ear', 'whl', 'gem', 'nupkg', 'vsix', 'crx', 'xpi'
);
