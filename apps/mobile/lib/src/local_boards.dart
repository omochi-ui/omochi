import 'dart:convert';
import 'dart:io';
import 'dart:math';

import 'package:path_provider/path_provider.dart';

import 'models.dart';
import 'native/bridge.dart';
import 'remote/board_layout.dart';
import 'remote/board_models.dart';
import 'remote/boards_repository.dart';

/// Only layout metadata lives here. A reference is usable solely while its
/// exact Gateway, service and Surface are available in the active session.
class LocalBoards implements BoardStorage {
  LocalBoards(this.identity, {this.directory});
  final String identity;
  final Directory? directory;
  static const _limit = 4 * 1024 * 1024;
  static Future<void> _writes = Future.value();

  @override
  bool get owner => true;
  @override
  bool get editLayout => true;
  @override
  bool get interact => true;

  Future<File> _file() async {
    final root = directory ?? await getApplicationSupportDirectory();
    final dir = Directory('${root.path}/boards');
    await dir.create(recursive: true);
    final name = base64Url.encode(utf8.encode(identity));
    return File('${dir.path}/$name.json');
  }

  void _validate(RemoteBoard board) {
    if (board.name.trim().isEmpty ||
        board.name.length > 256 ||
        board.panels.any(
          (p) => p.title.trim().isEmpty || p.title.length > 256,
        ) ||
        !validLayout(board.panels)) {
      throw BridgeException('InvalidBoard', 'Invalid layout');
    }
  }

  Future<List<RemoteBoard>> _read(File file) async {
    if (!await file.exists()) return [];
    if (await file.length() > _limit) {
      throw const FormatException('Board store too large');
    }
    final values = jsonDecode(await file.readAsString()) as List;
    final ids = <String>{};
    return values.map((value) {
      final board = RemoteBoard.fromJson(value as Json);
      if (board.id == null || !ids.add(board.id!) || board.revision == null) {
        throw const FormatException('Invalid stored board');
      }
      _validate(board);
      return board;
    }).toList();
  }

  @override
  Future<List<RemoteBoard>> list() async => _read(await _file());

  @override
  Future<RemoteBoard> get(String id) async => (await list()).firstWhere(
    (b) => b.id == id,
    orElse: () => throw BridgeException('NotFound', 'Board not found'),
  );

  @override
  Future<void> save(RemoteBoard board, {required bool create}) =>
      _change(board, create: create, delete: false);

  @override
  Future<void> delete(RemoteBoard board) =>
      _change(board, create: false, delete: true);

  Future<void> _change(
    RemoteBoard board, {
    required bool create,
    required bool delete,
  }) {
    // OS file locks do not serialize concurrent writes from the same process.
    final result = _writes.then((_) async {
      final file = await _file();
      final lock = await File('${file.path}.lock').open(mode: FileMode.append);
      try {
        await lock.lock(FileLock.blockingExclusive);
        final boards = await _read(file);
        final index = boards.indexWhere((item) => item.id == board.id);
        if (!create &&
            (index < 0 || boards[index].revision != board.revision)) {
          throw BridgeException('Conflict', 'Board changed');
        }
        if (delete) {
          boards.removeAt(index);
        } else {
          _validate(board);
          final random = Random.secure();
          final saved = RemoteBoard(
            id: create
                ? base64Url.encode(
                    List.generate(16, (_) => random.nextInt(256)),
                  )
                : board.id,
            revision: create ? 1 : board.revision! + 1,
            name: board.name.trim(),
            panels: board.panels,
          );
          if (create) {
            boards.add(saved);
          } else {
            boards[index] = saved;
          }
        }
        final bytes = utf8.encode(
          jsonEncode(boards.map((b) => b.toJson()).toList()),
        );
        if (bytes.length > _limit) {
          throw BridgeException('CapacityExceeded', 'Board store too large');
        }
        final next = File('${file.path}.new');
        await next.writeAsBytes(bytes, flush: true);
        await next.rename(file.path);
      } finally {
        await lock.close();
      }
    });
    _writes = result.then<void>((_) {}, onError: (Object _, StackTrace _) {});
    return result;
  }
}
