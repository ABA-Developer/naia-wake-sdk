import 'dart:io';

import 'package:code_assets/code_assets.dart';
import 'package:hooks/hooks.dart';

void main(List<String> args) async {
  await build(args, (input, output) async {
    if (!input.config.buildCodeAssets) return;

    final code = input.config.code;
    final os = code.targetOS;
    final simulator =
        os == OS.iOS && code.iOS.targetSdk == IOSSdk.iPhoneSimulator;
    final target =
        '${os.name}${simulator ? '-sim' : ''}'
        '-${code.targetArchitecture.name}';
    final library = input.packageRoot.resolve(
      'prebuilt/$target/${os.dylibFileName('naia_wake')}',
    );

    // Registered before the check, so that the hook runs again once the file is
    // added.
    output.dependencies.add(library);
    if (!File.fromUri(library).existsSync()) {
      // On a Windows or Linux ARM laptop, app tests that do not use NAIA must
      // still run.
      if (os != OS.android && os != OS.iOS) return;
      throw BuildError(
        message:
            'naia_wake has no library for $target '
            '(${library.toFilePath()} does not exist). '
            'Build it with scripts/build-flutter.sh in the naia-wake-sdk repo.',
      );
    }

    output.assets.code.add(
      CodeAsset(
        package: input.packageName,
        // Must match the file that contains the @Native declarations.
        name: 'src/bindings.dart',
        linkMode: DynamicLoadingBundled(),
        file: library,
      ),
    );
  });
}
