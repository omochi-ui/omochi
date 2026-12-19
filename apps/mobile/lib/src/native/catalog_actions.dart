import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:url_launcher/url_launcher.dart';

typedef LinkLauncher = Future<bool> Function(Uri);

Future<bool> launchExternalLink(Uri uri) =>
    launchUrl(uri, mode: LaunchMode.externalApplication);

/// Only explicit user actions enter this path. Media loads use Hub leases.
Future<void> openWebLink(Uri uri, LinkLauncher launch) async {
  if (uri.scheme != 'https' ||
      uri.host.isEmpty ||
      uri.userInfo.isNotEmpty ||
      uri.authority.contains('@') ||
      !await launch(uri)) {
    throw StateError('Cannot open this link');
  }
}

/// Keep the existing data model, mounted inputs and leases when the OS
/// language changes. Core observes the signal returned by the formatter.
class LocalDateFunction extends core.FunctionImplementation {
  LocalDateFunction(
    core.FunctionImplementation base,
    this.locale,
    this.forLanguage,
  ) : super(
        name: base.name,
        argumentSchema: base.argumentSchema,
        returnType: base.returnType,
        description: base.description,
        allowedCallers: base.declaredAllowedCallers,
        requiresUserActivation: base.declaredRequiresUserActivation,
        definition: base.definition,
      );

  final core.ReadonlySignal<String> locale;
  final core.FunctionImplementation Function(String) forLanguage;
  @override
  Object? execute(
    Map<String, dynamic> args,
    core.DataContext context, [
    core.CancellationSignal? cancellationSignal,
  ]) => core.computed(
    () => forLanguage(locale.value).execute(args, context, cancellationSignal),
  );
}
