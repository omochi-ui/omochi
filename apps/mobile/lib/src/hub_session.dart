import 'messages.dart';

import 'dart:async';
import 'dart:convert';

import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:flutter/foundation.dart';
import 'package:a2ui_flutter/a2ui_flutter.dart';

import 'context_codec.dart';
import 'models.dart';
import 'draft_state.dart';
import 'form_drafts.dart';
import 'surface_update.dart';
import 'log_redaction.dart';
import 'native/catalog_actions.dart';
import 'native/client.dart';
import 'native/client_remote.dart';
import 'native/map_template.dart';
import 'native/modal.dart';
import 'native/protocol.dart';
import 'native/resource_image.dart';
import 'native/store.dart';
import 'remote/models.dart';

class WireEntry {
  WireEntry(this.direction, this.body) : time = DateTime.now();
  final String direction, body;
  final DateTime time;
}

/// A2UI rendering and OS integration for the shared Rust Hub.
/// A connection epoch owns all async work.
/// No actions are buffered or replayed after a disconnect.
class HubSession extends ChangeNotifier {
  HubSession({
    NativeHubStore? nativeStore,
    this.launchLink = launchExternalLink,
    this.gatewayClientFactory = createSharedGatewayClient,
  }) : nativeStore = nativeStore ?? NativeHubStore() {
    _newRenderer();
  }
  late core.MessageProcessor<ComponentImplementation> renderer;
  late NativeModalRegistry _modals;

  int _epoch = 0;
  bool _disposed = false;
  final NativeHubStore nativeStore;
  final LinkLauncher launchLink;
  final _language = core.signal(messages.localeName);
  void setLanguage(String language) => _language.value = language;
  final GatewayClientFactory gatewayClientFactory;
  RemoteClient? get remoteClient =>
      _native is RemoteClient ? _native as RemoteClient : null;
  Future<bool> Function()? remoteLeaveGuard;
  HubClient? _native;
  HubClient? _closingNative;
  Future<void>? _nativeStopped;
  final Map<String, GatewaySurface> _renderScopes = {};
  final Map<String, String> _surfaceRenderIds = {};
  String? get nativeIdentity => _native?.identity;
  bool get nativeOnline => _native?.online ?? true;
  bool get canManageGateways => _native is GatewayClient;
  GatewayClient get _gateway => _native is GatewayClient
      ? _native as GatewayClient
      : throw StateError('Local gateway administration is unavailable');
  List<GatewayPeer> get gateways => _native?.peers ?? [];
  String status = 'Stopped';
  String? error;
  List<HubService> services = [];
  List<dynamic> connections = [];
  final List<WireEntry> log = [];

  final Set<String> _unscopedErrors = {};

  final Map<String, String> surfaceErrors = {};
  final _drafts = FormDrafts();
  final _receivedData = Expando<bool>();
  bool needsReview(String id) => _drafts.pending(id);
  bool awaitingDraftData(String id) {
    if (!needsReview(id)) return false;
    final model = contextForSurface(id);
    return _receivedData[model] != true ||
        model.componentsModel.get(model.rootId) == null;
  }

  bool canRestore(String id) =>
      !awaitingDraftData(id) && _drafts.canRestore(id, contextForSurface(id));

  List<String> skippedDrafts(String id) =>
      awaitingDraftData(id) ? [] : _drafts.skipped(id, contextForSurface(id));

  void reviewInput(
    String id, {
    required bool restore,
    bool discardPending = false,
  }) {
    if (!needsReview(id) || !surfaceIds.contains(id)) return;
    if (awaitingDraftData(id) != discardPending || restore && discardPending) {
      return;
    }
    try {
      _drafts.decide(id, contextForSurface(id), restore: restore);
    } catch (e) {
      error = messages.errorRenderingFailed(describeFailure(e));
    }
    _emit();
  }

  // These models stay current (including ACKed patches) but never mount
  // a resolver while their instance count is over the per-surface limit.
  final _overLimit = <String>{};
  bool overLimit(String id) => _overLimit.contains(id);
  int rendererVersion = 0;
  int get epoch => _epoch;
  List<String> get surfaceIds => renderer.model.allSurfaces
      .map((s) => s.id)
      .map((id) => _renderScopes[id]?.surfaceId ?? id)
      .toList();
  core.SurfaceModel<ComponentImplementation> contextForSurface(String id) =>
      renderer.model.getSurface(_surfaceRenderIds[id] ?? id)!;
  bool get connected => status == 'Connected';

  bool peerUnavailable(String id) {
    if (remoteClient != null) return !connected;
    final gateway = id.split('~').first;
    return connections.any(
      (c) =>
          c['id'] == gateway &&
          c['status'].toString().toLowerCase() != 'connected',
    );
  }

  void _emit() {
    if (!_disposed) notifyListeners();
  }

  void record(String direction, Object value) {
    final raw = diagnosticText(value);
    log.insert(
      0,
      WireEntry(
        direction,
        raw.length > 4096 ? '${raw.substring(0, 4096)}…' : raw,
      ),
    );
    if (log.length > 100) log.removeLast();
  }

  void _newRenderer() {
    _modals = NativeModalRegistry();
    ({String id, List<DraftOwner> owners}) draftOrigin(
      core.ComponentContext owner,
    ) => (
      id: _renderScopes[owner.surface.id]?.surfaceId ?? owner.surface.id,
      owners: draftOwners(owner.dataContext),
    );
    late final core.MessageProcessor<ComponentImplementation> processor;
    renderer = processor = core.MessageProcessor<ComponentImplementation>(
      onAction: (a) {
        if (_disposed || _applying || !identical(renderer, processor)) return;
        try {
          _submit({'action': a.toJson()});
        } catch (e) {
          error = messages.errorActionFailed(describeFailure(e));
          _emit();
        }
      },
      onError: (e) {
        if (!_disposed &&
            identical(renderer, processor) &&
            (e.surfaceId == null ||
                renderer.model.getSurface(e.surfaceId!) != null)) {
          _submit({'error': e.toJson()});
        }
      },
      catalogs: [
        ...nativeCatalogs(
          (surfaceId, uri) {
            final scope = _renderScopes[surfaceId];
            if (scope != null) return scope.image(uri);
            throw StateError(messages.errorImageNeedsNativeHub);
          },
          canPlay: (surfaceId) =>
              _renderScopes[surfaceId] is GatewayMediaSurface,
          media: (surfaceId, uri) {
            final scope = _renderScopes[surfaceId];
            if (scope is! GatewayMediaSurface) {
              throw UnsupportedError('This connection does not support media');
            }
            return scope.media(uri);
          },
          language: _language,
          launchLink: launchLink,
          useHub: () => true,
          modals: _modals,
          canRead: (node, path) {
            final owner = node.context!;
            final origin = draftOrigin(owner);
            return _drafts.canRead(
              origin.id,
              owner.surface,
              origin.owners,
              path,
            );
          },
          onEdit: (node, path, value) {
            final owner = node.context!;
            if (owner.surface.isDisposed) return;
            if (node.disposed || _applying) return;
            final origin = draftOrigin(owner);
            _drafts.edit(
              origin.id,
              owner.surface,
              owner.componentModel,
              path,
              owner.dataContext.resolvePath('.'),
              value,
              owners: origin.owners,
            );
          },
        ),
      ],
    );

    _unscopedErrors.clear();

    _renderScopes.clear();
    _surfaceRenderIds.clear();
    surfaceErrors.clear();
    _overLimit.clear();
    _drafts.clear();
    rendererVersion++;
  }

  void _clearRenderer() {
    _modals.clear();

    renderer.dispose();
    _newRenderer();
  }

  // Detach this model from mounted resolvers before applying a batch that
  // would instantiate too many nodes, even transiently. A new, unmounted
  // model can consume all updates synchronously before the transport ACK.
  void _detach(core.SurfaceModel surface) {
    final id = surface.id;
    final data = surface.dataModel.get('/');
    final create = {
      'surfaceId': id,
      'catalogId': surface.defaultCatalog!.id,
      'sendDataModel': surface.sendDataModel,
      if (surface.metadata != null) 'metadata': surface.metadata,
      if (surface.componentsModel.all.isNotEmpty)
        'components': [for (final c in surface.componentsModel.all) c.toJson()],
    };
    _modals.create(id);
    renderer.processMessages({
      'version': '1.0',
      'deleteSurface': {'surfaceId': id},
    });
    renderer.processMessages({'version': '1.0', 'createSurface': create});
    final replacement = renderer.model.getSurface(id)!;
    replacement.dataModel.set('/', data);
    _drafts.rebind(surface.dataModel, replacement.dataModel);
    _receivedData[replacement] = _receivedData[surface];
  }

  bool _applying = false;
  void receive(Object value) {
    if (_applying) throw StateError("Reentrant renderer update");
    _applying = true;
    try {
      _receive(value);
    } finally {
      _applying = false;
    }
  }

  void _receive(Object value) {
    try {
      if (value is String && utf8.encode(value).length > 4 * 1024 * 1024) {
        throw FormatException(messages.errorOversizedMessage);
      }
      final j = value is String
          ? jsonDecode(value) as Json
          : Map<String, dynamic>.from(value as Map);
      if (j['omochi'] == 'resources/1' && j['kind'] == 'hello') return;
      const keys = [
        'createSurface',
        'updateComponents',
        'updateDataModel',
        'deleteSurface',
      ];
      if (!const {'v0.9', '1.0'}.contains(j['version']) ||
          keys.where(j.containsKey).length != 1) {
        throw FormatException(messages.errorInvalidServerMessage);
      }
      record('IN', j);
      final key = keys.firstWhere(j.containsKey);
      final body = Map<String, dynamic>.from(j[key] as Map);
      final id = body['surfaceId'] as String;
      final previousId = _native?.usesScopedSurfaces == true
          ? _surfaceRenderIds[id]
          : id;
      final existing = previousId == null
          ? null
          : renderer.model.getSurface(previousId);
      if (key != 'createSurface' &&
          existing != null &&
          existing.protocolVersion != j['version']) {
        throw FormatException(messages.errorInvalidServerMessage);
      }
      if (j['version'] == '1.0' &&
          key == 'updateDataModel' &&
          !body.containsKey('value')) {
        throw FormatException(messages.errorInvalidServerMessage);
      }
      var renderMessage = j;
      FormUpdate? update;
      void Function(core.SurfaceModel)? commitBindings;
      GatewaySurface? scope;
      if (_native?.usesScopedSurfaces == true) {
        scope = _native!.surfaceFor(id);
        final renderId = key == 'deleteSurface'
            ? _surfaceRenderIds[id]
            : scope?.renderId;
        if (renderId == null) {
          if (key == 'deleteSurface') return;
          throw StateError('Render batch has no Surface handle');
        }
        final old = _surfaceRenderIds[id];
        if (old != renderId && key != 'createSurface') {
          throw StateError('Surface handle expired');
        }
        renderMessage = {
          ...j,
          key: {...body, 'surfaceId': renderId},
        };
      }
      final renderId = renderMessage[key]['surfaceId'] as String;
      if (j['version'] == '1.0') {
        if (key == 'createSurface' && body.containsKey('metadata')) {
          renderMessage = {
            ...renderMessage,
            key: {
              ...renderMessage[key],
              'metadata': metadataForCore(body['metadata']),
            },
          };
        }
        if (key == 'createSurface' && existing?.id == renderId) {
          throw FormatException(messages.errorInvalidServerMessage);
        }
        if (key == 'updateComponents' ||
            key == 'createSurface' && body.containsKey('components')) {
          final validated = validateComponents(
            body['components'],
            key == 'createSurface'
                ? body['catalogId'] as String
                : existing!.defaultCatalog!.id,
          );
          if (key == 'updateComponents') {
            update = _drafts.planComponents(
              id,
              () => renderer.model.getSurface(renderId)!.dataModel,
              validated,
            );
          }
          renderMessage = {
            ...renderMessage,
            key: {...renderMessage[key], 'components': validated},
          };
        }
        if (key == 'createSurface' && body.containsKey('dataModel')) {
          patchedModel(null, {'value': body['dataModel']});
          // Core would first apply each entry as a path, losing nulls
          // and rejecting literal 'constructor' keys. Install the root once.
          renderMessage = {
            ...renderMessage,
            key: Map<String, dynamic>.from(renderMessage[key])
              ..remove('dataModel'),
          };
        }
        final create = key == 'createSurface';
        if (key == 'updateDataModel') {
          update = _drafts.planUpdate(id, existing!.dataModel, body);
        }
        final root = create ? body['dataModel'] : update?.data;
        if (key == 'updateDataModel') {
          renderMessage = {
            ...j,
            key: {...body, 'surfaceId': renderId, 'path': '/', 'value': root},
          };
        }
        if (key != 'deleteSurface' && (create || !overLimit(id))) {
          try {
            commitBindings = _drafts.planExpansion(
              id,
              create ? null : existing,
              components: body['components'],
              data: root,
              invalidated: update?.invalidated ?? const {},
            );
          } on ExpansionExceeded {
            if (scope == null) rethrow;
            if (!create) _detach(existing!);
            _overLimit.add(id);
          }
        }
      } else if (key == 'updateDataModel' &&
          body.containsKey('value') &&
          body['value'] == null &&
          body['path'] != null &&
          body['path'] != '/' &&
          body['path'] != '') {
        // The legacy adapter loses the distinction between omitted and
        // explicit null. A complete root preserves the latter.
        final root = patchedModel(
          existing!.dataModel.get('/'),
          body,
          legacyNull: true,
        );
        renderMessage = {
          ...j,
          key: {'surfaceId': renderId, 'path': '/', 'value': root},
        };
      }
      if (existing != null &&
          (key == 'deleteSurface' || key == 'createSurface')) {
        _drafts.retract(
          id,
          existing,
          allowRestore: _renderScopes.containsKey(existing.id),
        );
      }
      renderer.processMessages(prepareMessage(renderMessage));
      update?.commit();
      commitBindings?.call(renderer.model.getSurface(renderId)!);
      if (key == 'updateDataModel' || key == 'updateComponents') {
        advanceDraftVersion(
          renderer.model.getSurface(renderId)!.dataModel,
          invalidated: update?.invalidated ?? const {},
        );
      }
      // Snapshot replay sends create, definitions, and the root model as
      // separate frames. An empty initial model still counts as received.
      if (key == 'createSurface' && body.containsKey('dataModel') ||
          key == 'updateDataModel' &&
              const [null, '', '/'].contains(body['path'])) {
        _receivedData[renderer.model.getSurface(renderId)!] = true;
      }
      if (key == 'updateComponents') {
        _drafts.checkForm(id, renderer.model.getSurface(renderId)!);
      }
      if (key == 'createSurface') {
        // Install the complete validated root before mounting any widgets.
        if (body['dataModel'] case final Map initial) {
          renderer.model.getSurface(renderId)!.dataModel.set('/', initial);
        }
        if (existing != null && existing.id != renderId) {
          _modals.remove(existing.id);
          renderer.processMessages({
            'version': existing.protocolVersion,
            'deleteSurface': {'surfaceId': existing.id},
          });
          _renderScopes.remove(existing.id);
        }
        _modals.create(renderId);
        surfaceErrors.remove(id);
      } else if (key == 'deleteSurface') {
        _modals.remove(renderId);
        _renderScopes.remove(renderId);
        _surfaceRenderIds.remove(id);
        _overLimit.remove(id);
        surfaceErrors.remove(id);
      }
      if (scope != null && key != 'deleteSurface') {
        if (overLimit(id)) {
          try {
            final surface = renderer.model.getSurface(renderId)!;
            _drafts.planExpansion(
              id,
              surface,
              invalidated: update?.invalidated ?? const {},
            )(surface);
            _overLimit.remove(id);
          } on ExpansionExceeded {
            _drafts.pruneDetached(
              id,
              renderer.model.getSurface(renderId)!,
              update?.invalidated ?? const {},
            );
          }
        }
        _renderScopes[renderId] = scope;
        _surfaceRenderIds[id] = renderId;
      }
    } catch (e) {
      error = messages.errorRenderingFailed(describeFailure(e));
      record('ERROR', error!);
      if (_native?.usesScopedSurfaces == true) rethrow;
    }
    _emit();
  }

  /// Scope model metadata to the target service, like the native Hub boundary.
  Json actionEnvelope(Json action) {
    if (_native?.usesScopedSurfaces == true) {
      final scope = _renderScopes[action['surfaceId']];
      if (scope == null ||
          peerUnavailable(scope.surfaceId) ||
          overLimit(scope.surfaceId) ||
          needsReview(scope.surfaceId)) {
        throw StateError('Surface handle expired');
      }
      action = {...action, 'surfaceId': scope.surfaceId};
    }
    // A2UI emits local ISO timestamps without an offset; the SDK requires RFC3339.
    action = {
      ...action,
      'timestamp':
          (DateTime.tryParse(action['timestamp']?.toString() ?? '') ??
                  DateTime.now())
              .toUtc()
              .toIso8601String(),
    };
    final target = action['surfaceId'] as String;
    if (contextForSurface(target).protocolVersion == '1.0') {
      return {'version': '1.0', 'action': action};
    }
    final models = <String, dynamic>{};
    for (final id in surfaceIds) {
      if (contextForSurface(id).protocolVersion == 'v0.9' &&
          contextForSurface(id).sendDataModel &&
          channelOf(id) == channelOf(target)) {
        models[id] = contextForSurface(id).dataModel.get('/');
      }
    }
    return {
      'version': 'v0.9',
      'action': action,
      'metadata': {
        'a2uiClientDataModel': {'version': 'v0.9', 'surfaces': models},
      },
    };
  }

  void _submit(Json message) {
    if (message['error'] case final Map failure) {
      final renderId = failure['surfaceId'];
      final id = _renderScopes[renderId]?.surfaceId ?? renderId;
      if (id is String) {
        final detail = failure['message'].toString();
        if (surfaceErrors[id] == detail) return;
        surfaceErrors[id] = detail;
      } else {
        final fingerprint = jsonEncode(failure);
        if (!_unscopedErrors.add(fingerprint)) return;
        if (_unscopedErrors.length > 100) {
          _unscopedErrors.remove(_unscopedErrors.first);
        }
      }
      record('ERROR', message);
      // Surface may report during build; defer ChangeNotifier notifications.
      scheduleMicrotask(_emit);
      return;
    }
    if (!connected) throw StateError(messages.errorDisconnectedAction);
    final scope = _renderScopes[message['action']?['surfaceId']];
    final envelope = actionEnvelope(
      Map<String, dynamic>.from(message['action']),
    );
    record('OUT', envelope);
    {
      final native = _native;
      final epoch = _epoch;
      if (native == null) throw StateError(messages.errorStoppedHub);
      unawaited(
        (scope != null
                ? scope.send(envelope)
                : native is GatewayClient
                ? native.send(envelope)
                : Future<void>.error(StateError('Surface handle expired')))
            .catchError((Object e) {
              if (epoch == _epoch) {
                error = messages.errorActionFailed(describeFailure(e));
                _emit();
              }
            }),
      );
    }
    _emit();
  }

  Future<void> _stop() {
    _modals.clear();
    _epoch++;
    _closingNative ??= _native;
    _native = null;
    return _nativeStopped ??= _closeNative();
  }

  Future<void> _closeNative() async {
    try {
      // Keep ownership until close releases the native identity lease. A failed
      // attempt can be retried, but must never allow a competing client to start.
      await Future<void>.sync(() => _closingNative?.close());
      _closingNative = null;
    } finally {
      _nativeStopped = null;
    }
  }

  Future<void> startNative() async {
    if (_disposed) throw StateError('Hub session is disposed');
    final stopped = _stop();
    status = 'Starting';
    error = null;
    services = [];
    connections = [];
    log.clear();
    _clearRenderer();
    final epoch = _epoch;
    _emit();
    try {
      await stopped;
      if (epoch != _epoch) return;
      final native = gatewayClientFactory(
        store: nativeStore,
        onMessage: (message) {
          if (epoch == _epoch) receive(message);
        },
        onRetract: (route) {
          if (epoch != _epoch) return;
          for (final id
              in surfaceIds.where((id) => channelOf(id) == route).toList()) {
            receive({
              'version': contextForSurface(id).protocolVersion,
              'deleteSurface': {'surfaceId': id},
            });
          }
        },
        onEvent: (event) {
          if (epoch == _epoch) {
            record('IROH', event);
            error = event;
            _emit();
          }
        },
      );
      _native = native;
      native.addListener(() {
        if (epoch != _epoch) return;
        services = native.services;
        connections = native.connections;
        status = native is RemoteClient
            ? switch (native.state) {
                RemoteConnectionState.connected => 'Connected',
                RemoteConnectionState.connecting => 'Starting',
                RemoteConnectionState.disconnected => 'Reconnecting',
                RemoteConnectionState.suspended => 'Suspended',
                RemoteConnectionState.failed => 'Unavailable',
                RemoteConnectionState.closed => 'Stopped',
              }
            : connections.any(
                (c) => c['status'].toString().toLowerCase() == 'connected',
              )
            ? 'Connected'
            : native.peers.isEmpty
            ? 'Ready'
            : 'Reconnecting';
        _emit();
      });
      await native.start();
      if (epoch == _epoch) _emit();
    } catch (e) {
      if (epoch == _epoch) {
        status = 'Unavailable';
        error = messages.errorHubFailed(describeFailure(e));
        _emit();
      }
      rethrow;
    }
  }

  Future<void> pairGateway(String invitation) async {
    if (_native == null || status == 'Unavailable') {
      await startNative();
    }
    try {
      await _gateway.pair(invitation);
      error = null;
    } catch (e) {
      error = messages.errorPairingFailed(describeFailure(e));
      _emit();
      rethrow;
    }
  }

  Future<void> forgetGateway(String id) async {
    for (final surface in surfaceIds.where((s) => s.startsWith('$id~'))) {
      _modals.remove(_surfaceRenderIds[surface] ?? surface);
    }
    _drafts.forget(id);
    await _gateway.forget(id);
  }

  void retryGateway(String id) => _native?.retry(id);
  Future<void> setNativeOnline(bool online) async {
    await _gateway.setOnline(online);
  }

  Future<void> suspendNative() async {
    _modals.clear();
    await _native?.suspend();
  }

  Future<void> resumeNative() async {
    await _native?.resume();
  }

  /// Await endpoint shutdown when replacing an app session or in integration tests.
  Future<void> stopNative() async {
    final stopped = _stop();
    final epoch = _epoch;
    await stopped;
    if (epoch != _epoch) return;
    services = [];
    connections = [];
    status = 'Stopped';
    if (!_disposed) _clearRenderer();
    _emit();
  }

  @override
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    unawaited(
      _stop().catchError((Object failure) {
        // dispose cannot return a Future. Observe its shutdown failure without
        // changing the rejected Future returned to any awaiting start or stop.
        error = messages.errorHubFailed(describeFailure(failure));
        record('ERROR', error!);
      }),
    );

    renderer.dispose();
    super.dispose();
  }
}
