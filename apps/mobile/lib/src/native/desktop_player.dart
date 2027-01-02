import 'dart:convert';
import 'dart:ffi';
import 'dart:io';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';

// Bind the existing native renderer player ABI. Only pass a data URL
// constructed from Hub-approved bytes, never a service-provided URL.
final class _Bytes extends Struct {
  external Pointer<Uint8> data;
  @Size()
  external int length;
}

typedef _Handle = Pointer<Void>;

class DesktopPlayer {
  DesktopPlayer(Uint8List bytes, bool video, {DynamicLibrary? library})
    : _lib = library ?? _bundled() {
    final create = _lib
        .lookupFunction<
          _Handle Function(_Bytes, Bool),
          _Handle Function(_Bytes, bool)
        >('omochi_player_new');
    final url = 'data:application/octet-stream;base64,${base64Encode(bytes)}';
    final slice = calloc<_Bytes>();
    final data = url.toNativeUtf8(allocator: calloc);
    try {
      slice.ref.data = data.cast();
      slice.ref.length = url.length;
      _handle = create(slice.ref, video);
      if (_handle == nullptr) throw UnsupportedError('libmpv unavailable');
    } finally {
      calloc.free(data);
      calloc.free(slice);
    }
  }

  static DynamicLibrary _bundled() {
    final dir = File(Platform.resolvedExecutable).parent.uri;
    final file = Platform.isWindows
        ? 'omochi_renderer_ffi.dll'
        : 'lib/libomochi_renderer_ffi.so';
    return DynamicLibrary.open(dir.resolve(file).toFilePath());
  }

  final DynamicLibrary _lib;
  late final _Handle _handle;
  late final _failed = _lib
      .lookupFunction<Bool Function(_Handle), bool Function(_Handle)>(
        'omochi_player_failed',
      );
  late final _paused = _lib
      .lookupFunction<Bool Function(_Handle), bool Function(_Handle)>(
        'omochi_player_paused',
      );
  late final _pause = _lib
      .lookupFunction<
        Void Function(_Handle, Bool),
        void Function(_Handle, bool)
      >('omochi_player_pause');
  late final _free = _lib
      .lookupFunction<Void Function(_Handle), void Function(_Handle)>(
        'omochi_player_free',
      );
  late final _dimensions = _lib
      .lookupFunction<
        Bool Function(_Handle, Pointer<Uint32>, Pointer<Uint32>),
        bool Function(_Handle, Pointer<Uint32>, Pointer<Uint32>)
      >('omochi_player_dimensions');
  late final _frame = _lib
      .lookupFunction<
        _Handle Function(_Handle, Uint32, Uint32),
        _Handle Function(_Handle, int, int)
      >('omochi_player_frame');
  late final _pixels = _lib
      .lookupFunction<
        Pointer<Uint8> Function(_Handle),
        Pointer<Uint8> Function(_Handle)
      >('omochi_image_data');
  late final _release = _lib
      .lookupFunction<Void Function(_Handle), void Function(_Handle)>(
        'omochi_image_free',
      );

  late final _position = _lib
      .lookupFunction<Double Function(_Handle), double Function(_Handle)>(
        'omochi_player_position',
      );
  double get position => _position(_handle);

  bool get failed => _failed(_handle);
  bool get paused => _paused(_handle);
  set paused(bool value) => _pause(_handle, value);

  ({int width, int height, Uint8List pixels})? frame() {
    final size = calloc<Uint32>(2);
    try {
      if (!_dimensions(_handle, size, size + 1)) return null;
      // Bound the number of pixels copied across the FFI on every tick.
      final scale = (size[0] > size[1] ? size[0] : size[1]) / 640;
      final width = (size[0] / scale).round().clamp(1, 640);
      final height = (size[1] / scale).round().clamp(1, 640);
      final image = _frame(_handle, width, height);
      if (image == nullptr) return null;
      try {
        final pixels = Uint8List.fromList(
          _pixels(image).asTypedList(width * height * 4),
        );
        return (width: width, height: height, pixels: pixels);
      } finally {
        _release(image);
      }
    } finally {
      calloc.free(size);
    }
  }

  void dispose() => _free(_handle);
}
