import 'dart:async';

import 'package:app_links/app_links.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart' as modern;
import 'package:a2ui_flutter/a2ui_flutter.dart';

import '../l10n/generated/app_messages.dart';
import 'hub_session.dart';
import 'input_review.dart';
import 'local_boards.dart';
import 'messages.dart';
import 'models.dart';
import 'native/protocol.dart';
import 'remote_connections.dart';
import 'remote_boards.dart';
import 'remote/navigation_controller.dart';
import 'remote/invitation_routing.dart';
import 'remote/boards_repository.dart';
import 'remote/repository.dart';

class MobileApp extends StatelessWidget {
  const MobileApp({super.key, required this.links, this.session});
  final Stream<Uri> links;
  final HubSession? session;
  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'Omochi',
    localizationsDelegates: const [
      ...AppMessages.localizationsDelegates,
      modern.GlobalMaterialLocalizations.delegate,
    ],
    supportedLocales: AppMessages.supportedLocales,
    theme: ThemeData(
      colorSchemeSeed: const Color(0xff6450aa),
      useMaterial3: true,
    ),
    home: MobileHome(links: links, session: session),
  );
}

class MobileHome extends StatefulWidget {
  const MobileHome({
    super.key,
    required this.links,
    this.session,
    this.invitationRouting,
    this.remoteRepository,
    this.onHubInvitation,
  });
  final HubSession? session;
  final Stream<Uri> links;
  final InvitationRouting? invitationRouting;
  final RemoteRepository? remoteRepository;
  final Future<void> Function(String)? onHubInvitation;
  @override
  State<MobileHome> createState() => _MobileHomeState();
}

class _MobileHomeState extends State<MobileHome> with WidgetsBindingObserver {
  late final hub = widget.session ?? HubSession();
  late final navigation = HubNavigationController(
    hub,
    widget.remoteRepository ?? NativeRemoteRepository.mobile(),
  );
  late final invitationRouting =
      widget.invitationRouting ?? InvitationRouting(invite);
  late final InvitationRoute invitationRoute;
  Future<void>? connectionsRoute;
  StreamSubscription<Uri>? subscription;
  String? pending;
  String? selected;
  String? reconnectingSurface;
  int tab = 0;
  bool busy = false;
  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    hub.addListener(changed);
    navigation.addListener(changed);
    final ready = navigation.start();
    if (widget.session == null) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        unawaited(restoreSelectedHub());
      });
    }
    unawaited(
      ready.catchError((Object e) {
        if (mounted) notice(describeFailure(e));
      }),
    );
    invitationRoute = invitationRouting.enter(
      (input) =>
          widget.onHubInvitation?.call(input) ?? showHubConnections(input),
      mayLeave: () => hub.remoteLeaveGuard?.call() ?? Future.value(true),
    );
    if (widget.invitationRouting == null) {
      subscription = widget.links.listen((uri) {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted) {
            unawaited(
              invitationRouting
                  .dispatch(uri.toString())
                  .catchError((Object e) => notice(describeFailure(e))),
            );
          }
        });
        WidgetsBinding.instance.ensureVisualUpdate();
      }, onError: (Object e) => notice(describeFailure(e)));
    }
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    hub.setLanguage(messagesFor(context).localeName);
  }

  void changed() {
    if (!mounted) return;
    final id = selected;
    if (id == null) {
      reconnectingSurface = null;
    } else if (!hub.surfaceIds.contains(id) || hub.peerUnavailable(id)) {
      reconnectingSurface = id;
    } else if (reconnectingSurface == id) {
      reconnectingSurface = null;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted &&
            selected == id &&
            !hub.peerUnavailable(id) &&
            hub.surfaceIds.contains(id)) {
          notice(messagesFor(context).hubConnected);
        }
      });
    }
    setState(() {});
  }

  void notice(String text) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(text)));
  }

  Future<void> restoreSelectedHub() async {
    try {
      await navigation.ready;
      final selectedHub = await navigation.hasSelectedHub;
      if (mounted && selectedHub && pending == null && !navigation.choosing) {
        await showHubConnections(null, true);
      }
    } catch (e) {
      notice(describeFailure(e));
    }
  }

  Future<void> run(Future<void> Function() action) async {
    if (busy) return;
    setState(() => busy = true);
    try {
      await navigation.ready;
      await action();
    } catch (e) {
      notice(describeFailure(e));
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Future<void> showHubConnections([String? input, bool restore = false]) async {
    if (busy || navigation.choosing) return;
    await navigation.ready;
    if (!mounted) return;
    final route = ModalRoute.of(context);
    final choosing = navigation.choose(
      prepareRoute: () =>
          Navigator.of(context).popUntil((candidate) => candidate == route),
      present: () => Navigator.of(context).push(
        MaterialPageRoute<void>(
          builder: (_) => RemoteConnections(
            invitation: input,
            restore: restore,
            invitationRouting: invitationRouting,
            repository: navigation.repository,
          ),
        ),
      ),
    );
    connectionsRoute = choosing;
    try {
      await choosing;
    } finally {
      connectionsRoute = null;
    }
  }

  Future<void> invite(String input) async {
    if (isHubInvitation(input)) {
      await invitationRouting.dispatch(input);
      return;
    }
    GatewayInvitation invitation;
    try {
      invitation = GatewayInvitation.parse(input);
    } catch (e) {
      notice(describeFailure(e));
      return;
    }
    final key = '${invitation.address.id}/${invitation.secret}';
    if (pending == key) return;
    if (pending != null || busy) {
      notice(messagesFor(context).invitationPending);
      return;
    }
    pending = key;
    try {
      await navigation.ready;
      if (!mounted) return;
      final choosing = connectionsRoute;
      if (choosing != null) {
        if (!await invitationRouting.mayReturnToLocal() || !mounted) return;
        final route = ModalRoute.of(context);
        Navigator.of(context).popUntil((candidate) => candidate == route);
        // Pair only after remote shutdown and local endpoint resumption.
        await choosing;
      }
      if (!mounted || !hub.canManageGateways) return;
      final accepted = await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: Text(messagesFor(context).addGateway),
          content: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(messagesFor(context).addOnDevice),
                const SizedBox(height: 16),
                SelectableText(invitation.address.id),
                const SizedBox(height: 12),
                Text(
                  messagesFor(context).expiresAt(
                    DateTime.fromMillisecondsSinceEpoch(
                      invitation.expires * 1000,
                    ).toLocal().toString(),
                  ),
                ),
              ],
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context, false),
              child: Text(messagesFor(context).cancel),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(context, true),
              child: Text(messagesFor(context).addOnDeviceButton),
            ),
          ],
        ),
      );
      if (accepted == true && mounted) {
        await run(() async {
          GatewayInvitation.parse(input); // Recheck expiry after confirmation.
          await hub.pairGateway(input);
          if (mounted) {
            setState(() => tab = 0);
            notice(messagesFor(context).gatewayAdded);
          }
        });
      }
    } finally {
      pending = null;
    }
  }

  Future<void> paste() async {
    final text = TextEditingController();
    final result = await showDialog<String>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(messagesFor(context).gatewayInvitation),
        content: SizedBox(
          width: 460,
          child: TextField(
            controller: text,
            autofocus: true,
            maxLines: 4,
            decoration: InputDecoration(
              hintText: messagesFor(context).invitationExample,
            ),
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: Text(messagesFor(context).cancel),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, text.text),
            child: Text(messagesFor(context).continueButton),
          ),
        ],
      ),
    );
    // Dialog's exit animation may still reference its controller.
    await Future<void>.delayed(const Duration(milliseconds: 300));
    text.dispose();
    if (result != null && mounted) await invite(result);
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state != AppLifecycleState.resumed &&
        state != AppLifecycleState.paused &&
        state != AppLifecycleState.detached) {
      return;
    }
    unawaited(
      navigation
          .setForeground(state == AppLifecycleState.resumed)
          .catchError((Object e) => notice(describeFailure(e))),
    );
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    subscription?.cancel();
    invitationRouting.leave(invitationRoute);
    navigation.removeListener(changed);
    navigation.dispose();
    hub.removeListener(changed);
    hub.dispose();
    super.dispose();
  }

  String _status(String status) {
    final l = messagesFor(context);
    return switch (status.toLowerCase()) {
      'ready' => l.hubReady,
      'connected' => l.hubConnected,
      'reconnecting' => l.hubReconnecting,
      'connecting' || 'starting' => l.hubStarting,
      'unavailable' || 'disconnected' => l.hubUnavailable,
      'suspended' => l.hubSuspended,
      'stopped' => l.hubStopped,
      _ => status,
    };
  }

  Widget _service(HubService service, List<String> ids) {
    final choices = ids
        .where((id) => channelOf(id) == service.id && !hub.peerUnavailable(id))
        .toList();
    void open(String id) => setState(() => selected = id);
    final detail = service.detail ?? _status(service.status);
    if (choices.length == 1) {
      final id = choices.single;
      return Card(
        child: Semantics(
          button: true,
          label: messagesFor(context).openApp(service.name),
          onTap: () => open(id),
          excludeSemantics: true,
          child: ListTile(
            title: Text(service.name),
            subtitle: Text(id.substring(id.indexOf('/') + 1)),
            trailing: const Icon(Icons.chevron_right),
            onTap: () => open(id),
          ),
        ),
      );
    }
    return Card(
      child: Column(
        children: [
          ListTile(title: Text(service.name), subtitle: Text(detail)),
          for (final id in choices)
            ListTile(
              title: Text(id.substring(id.indexOf('/') + 1)),
              trailing: const Icon(Icons.chevron_right),
              onTap: () => open(id),
            ),
        ],
      ),
    );
  }

  String _peerName(GatewayPeer peer) {
    final prefix = peer.id.substring(0, 8);
    final name =
        hub.services
            .where((s) => s.nodeId == peer.id && s.nodeName?.isNotEmpty == true)
            .firstOrNull
            ?.nodeName ??
        hub.connections
            .where((c) => c['id'] == peer.id && c['name'] is String)
            .firstOrNull?['name'] ??
        peer.name;
    return name == 'Gateway $prefix' ? name : '$name · $prefix';
  }

  void _retry() {
    final ready = navigation.start();
    if (widget.session == null) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        unawaited(restoreSelectedHub());
      });
    }
    unawaited(ready.catchError((Object e) => notice(describeFailure(e))));
  }

  @override
  Widget build(BuildContext context) {
    final ids = hub.surfaceIds;
    final storageError =
        hub.status == 'Unavailable' &&
        hub.error?.contains('secure identity storage is unavailable') == true;
    final surface =
        selected != null &&
            ids.contains(selected) &&
            !hub.peerUnavailable(selected!)
        ? selected
        : null;
    final reconnecting =
        hub.status == 'Reconnecting' || selected != null && surface == null;
    final surfaceContext = surface == null
        ? null
        : hub.contextForSurface(surface);
    return Scaffold(
      appBar: AppBar(
        title: Text(
          tab == 0
              ? messagesFor(context).apps
              : messagesFor(context).connections,
        ),
        actions: [
          if (hub.remoteClient == null)
            IconButton(
              tooltip: messagesFor(context).remoteHubConnections,
              icon: const Icon(Icons.hub_outlined),
              onPressed: () => showHubConnections(),
            ),
          if (hub.remoteClient != null ||
              hub.canManageGateways && hub.nativeIdentity != null)
            IconButton(
              tooltip: messagesFor(context).remoteBoards,
              icon: const Icon(Icons.dashboard_outlined),
              onPressed: () {
                final remote = hub.remoteClient;
                final BoardStorage repository = remote != null
                    ? RemoteBoardsRepository(remote)
                    : LocalBoards(hub.nativeIdentity!);
                Navigator.of(context).push(
                  MaterialPageRoute<void>(
                    builder: (_) =>
                        RemoteBoards(repository: repository, session: hub),
                  ),
                );
              },
            ),

          if (hub.status == 'Unavailable' && !storageError)
            IconButton(
              tooltip: messagesFor(context).retry,
              onPressed: busy ? null : _retry,
              icon: const Icon(Icons.refresh),
            ),
        ],
      ),
      body: SafeArea(
        child: Column(
          children: [
            if (busy) const LinearProgressIndicator(),
            if (hub.error != null && !storageError)
              MaterialBanner(
                content: Text(hub.error!),
                actions: [
                  TextButton(
                    onPressed: () => setState(() => hub.error = null),
                    child: Text(messagesFor(context).dismiss),
                  ),
                ],
              ),
            Expanded(
              child: tab == 0
                  ? surface != null
                        ? Focus(
                            autofocus: true,
                            onKeyEvent: (_, event) {
                              if (event is KeyDownEvent &&
                                  (event.logicalKey ==
                                          LogicalKeyboardKey.escape ||
                                      event.logicalKey ==
                                              LogicalKeyboardKey.arrowLeft &&
                                          HardwareKeyboard
                                              .instance
                                              .isAltPressed)) {
                                setState(() => selected = null);
                                return KeyEventResult.handled;
                              }
                              return KeyEventResult.ignored;
                            },
                            child: Padding(
                              padding: const EdgeInsets.all(16),
                              child: Column(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  TextButton.icon(
                                    onPressed: () =>
                                        setState(() => selected = null),
                                    icon: const Icon(Icons.arrow_back),
                                    label: Text(messagesFor(context).apps),
                                  ),
                                  if (hub.surfaceErrors[surface] != null)
                                    Text(hub.surfaceErrors[surface]!),
                                  if (hub.overLimit(surface))
                                    Text(messagesFor(context).expansionExceeded)
                                  else if (hub.needsReview(surface))
                                    Expanded(child: InputReview(hub, surface))
                                  else
                                    Expanded(
                                      child: IgnorePointer(
                                        ignoring:
                                            hub.remoteClient != null &&
                                            !hub.remoteClient!.interact,
                                        child: A2uiSurface(
                                          key: ValueKey(
                                            '${hub.rendererVersion}/${surfaceContext!.id}',
                                          ),
                                          surface: surfaceContext,
                                        ),
                                      ),
                                    ),
                                ],
                              ),
                            ),
                          )
                        : ListView(
                            padding: const EdgeInsets.all(16),
                            children: [
                              if (storageError) ...[
                                Text(messagesFor(context).keyringUnavailable),
                                TextButton(
                                  onPressed: busy ? null : _retry,
                                  child: Text(messagesFor(context).retry),
                                ),
                              ] else if (reconnecting) ...[
                                Text(messagesFor(context).reconnectingApps),
                                if (selected != null)
                                  TextButton.icon(
                                    onPressed: () =>
                                        setState(() => selected = null),
                                    icon: const Icon(Icons.arrow_back),
                                    label: Text(messagesFor(context).apps),
                                  ),
                              ] else if (hub.services.isEmpty) ...[
                                Padding(
                                  padding: const EdgeInsets.all(24),
                                  child: Text(
                                    hub.gateways.isEmpty
                                        ? messagesFor(context)
                                              .startWithInvitation
                                        : messagesFor(context).waitingForApps,
                                  ),
                                ),
                                if (hub.gateways.isEmpty &&
                                    hub.canManageGateways)
                                  FilledButton(
                                    onPressed: busy ? null : paste,
                                    child: Text(
                                      messagesFor(context).pasteInvitation,
                                    ),
                                  ),
                              ],
                              for (final service in hub.services)
                                _service(service, ids),
                            ],
                          )
                  : ListView(
                      padding: const EdgeInsets.all(16),
                      children: [
                        if (hub.canManageGateways)
                          FilledButton.icon(
                            onPressed: busy ? null : paste,
                            icon: const Icon(Icons.add),
                            label: Text(messagesFor(context).addGateway),
                          ),
                        const SizedBox(height: 16),
                        Text(_status(hub.status)),
                        if (hub.nativeIdentity != null)
                          ListTile(
                            title: Text(messagesFor(context).deviceIdentity),
                            subtitle: SelectableText(hub.nativeIdentity!),
                          ),
                        if (hub.canManageGateways)
                          SwitchListTile(
                            title: Text(messagesFor(context).internetRelays),
                            value: hub.nativeOnline,
                            onChanged: busy
                                ? null
                                : (value) =>
                                      run(() => hub.setNativeOnline(value)),
                          ),
                        for (final peer in hub.gateways)
                          Card(
                            child: Column(
                              children: [
                                ListTile(
                                  title: Text(_peerName(peer)),
                                  subtitle: Text(
                                    hub.connections
                                        .where(
                                          (c) => c['id'] == peer.address.id,
                                        )
                                        .map((c) => _status(c['status']))
                                        .join(', '),
                                  ),
                                ),
                                OverflowBar(
                                  children: [
                                    TextButton(
                                      onPressed: busy
                                          ? null
                                          : () => hub.retryGateway(
                                              peer.address.id,
                                            ),
                                      child: Text(messagesFor(context).retry),
                                    ),
                                    TextButton(
                                      onPressed: busy
                                          ? null
                                          : () async {
                                              final yes = await showDialog<bool>(
                                                context: context,
                                                builder: (context) =>
                                                    AlertDialog(
                                                      title: Text(
                                                        messagesFor(context)
                                                            .forgetGatewayTitle,
                                                      ),
                                                      content: Text(
                                                        messagesFor(
                                                          context,
                                                        ).forgetLocalExplanation,
                                                      ),
                                                      actions: [
                                                        TextButton(
                                                          onPressed: () =>
                                                              Navigator.pop(
                                                                context,
                                                                false,
                                                              ),
                                                          child: Text(
                                                            messagesFor(context)
                                                                .cancel,
                                                          ),
                                                        ),
                                                        FilledButton(
                                                          onPressed: () =>
                                                              Navigator.pop(
                                                                context,
                                                                true,
                                                              ),
                                                          child: Text(
                                                            messagesFor(context)
                                                                .forget,
                                                          ),
                                                        ),
                                                      ],
                                                    ),
                                              );
                                              if (yes == true) {
                                                await run(
                                                  () => hub.forgetGateway(
                                                    peer.address.id,
                                                  ),
                                                );
                                              }
                                            },
                                      child: Text(messagesFor(context).forget),
                                    ),
                                  ],
                                ),
                              ],
                            ),
                          ),
                      ],
                    ),
            ),
          ],
        ),
      ),
      bottomNavigationBar: NavigationBar(
        selectedIndex: tab,
        onDestinationSelected: (value) => setState(() => tab = value),
        destinations: [
          NavigationDestination(
            icon: const Icon(Icons.apps),
            label: messagesFor(context).apps,
          ),
          NavigationDestination(
            icon: const Icon(Icons.link),
            label: messagesFor(context).connections,
          ),
        ],
      ),
    );
  }
}

Stream<Uri> mobileLinks() => AppLinks().uriLinkStream;
