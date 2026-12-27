import 'dart:io';

import 'package:code_assets/code_assets.dart';
import 'package:hooks/hooks.dart';

/// 미리 빌드한 직접 연결 라이브러리(`crates/harkroom-phone`)를 앱에 넣는다.
///
/// **여기서 Rust 를 빌드하지 않는다** — 서명 재료가 있는 자리에서 남의 빌드 스크립트가 돌지 않게, `tool/build-direct.sh` 를 비밀값 없는
/// 자리에서 먼저 돌린다. 파일이 없으면 넣지 않고, 그 앱은 https 로만 간다. 출시 빌드는 `tool/check-direct.sh` 가 빠진 것을 막는다.
void main(List<String> args) => build(args, (input, output) async {
      if (!input.config.buildCodeAssets || input.config.code.targetOS != OS.iOS) return;
      final code = input.config.code;
      final sdk = code.iOS.targetSdk == IOSSdk.iPhoneSimulator ? 'sim' : 'ios';
      final folder = input.packageRoot.resolve('native/');
      final file = folder.resolve('$sdk-${code.targetArchitecture.name}/libharkroom_phone.dylib');
      output.dependencies.add(file);
      if (!File.fromUri(file).existsSync()) return;
      output.assets.code.add(CodeAsset(
        package: input.packageName,
        name: 'direct/direct_native.dart',
        linkMode: DynamicLoadingBundled(),
        file: file,
      ));
    });
