const fs = require('fs');
const path = require('path');

const { AndroidConfig, withAndroidManifest, withDangerousMod } = require('expo/config-plugins');

/** The app talks to its core on loopback in the clear. A release build permits that and nothing else. */
const LOOPBACK_ONLY = `<?xml version="1.0" encoding="utf-8"?>
<network-security-config>
    <domain-config cleartextTrafficPermitted="true">
        <domain includeSubdomains="false">127.0.0.1</domain>
        <domain includeSubdomains="false">localhost</domain>
    </domain-config>
</network-security-config>
`;

/** A debug build also gets its code from Metro, on any address. */
const ALL_HOSTS = `<?xml version="1.0" encoding="utf-8"?>
<network-security-config>
    <base-config cleartextTrafficPermitted="true" />
</network-security-config>
`;

const RULES = { main: LOOPBACK_ONLY, debug: ALL_HOSTS, debugOptimized: ALL_HOSTS };

module.exports = function withLoopbackCleartext(config) {
  config = withAndroidManifest(config, (manifest) => {
    const application = AndroidConfig.Manifest.getMainApplicationOrThrow(manifest.modResults);
    application.$['android:networkSecurityConfig'] = '@xml/network_security_config';
    return manifest;
  });
  return withDangerousMod(config, [
    'android',
    (project) => {
      for (const [variant, rules] of Object.entries(RULES)) {
        const folder = path.join(project.modRequest.platformProjectRoot, 'app', 'src', variant, 'res', 'xml');
        fs.mkdirSync(folder, { recursive: true });
        fs.writeFileSync(path.join(folder, 'network_security_config.xml'), rules);
      }
      return project;
    },
  ]);
};
