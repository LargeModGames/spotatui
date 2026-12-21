Pod::Spec.new do |s|
  s.name           = 'SpotatuiCore'
  s.version        = '0.1.0'
  s.summary        = 'The spotatui core inside the iOS app'
  s.description    = 'Starts the spotatui core, a Rust static library, and returns its launch URL.'
  s.license        = 'MIT'
  s.author         = 'LargeModGames'
  s.homepage       = 'https://github.com/LargeModGames/spotatui'
  s.platforms      = { :ios => '17.0' }
  s.swift_version  = '5.9'
  s.source         = { git: 'https://github.com/LargeModGames/spotatui.git' }
  s.static_framework = true

  s.dependency 'ExpoModulesCore'

  s.source_files = '*.{h,swift}'
  # Built by cargo from mobile/core and copied here; one slice, arm64 devices only.
  s.vendored_libraries = 'libspotatui_mobile.a'
  s.frameworks = 'Security', 'CoreFoundation', 'SystemConfiguration', 'AudioToolbox', 'CoreAudio', 'AVFoundation', 'MediaPlayer', 'UIKit', 'WebKit'
  s.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
    'SWIFT_COMPILATION_MODE' => 'wholemodule'
  }
end
