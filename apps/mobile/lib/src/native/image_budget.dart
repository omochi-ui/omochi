import 'dart:ui' as ui;

/// Limits verified with eight 1024×1024 images on Android x86_64.
/// These bound retained pixels, not the whole process RSS.
/// No service image participates in Flutter's process-wide ImageCache.
class NativeImageBudget {
  static const maxEncodedBytes = 8 * 1024 * 1024;
  static const maxPixels = 4 * 1024 * 1024;
  static const maxDimension = 8192;
  static const maxDecodedBytes = 32 * 1024 * 1024;
  static const maxLoading = 2;
  static final shared = NativeImageBudget();
  int _loading = 0, _decoded = 0, _encoded = 0;
  int get animatedBytes => _encoded;

  // A running codec retains its input and can hold two frames during a swap.
  void Function() reserveAnimation(int bytes, int width, int height) {
    if (_encoded + bytes > maxLoading * maxEncodedBytes) {
      throw StateError('Animation exceeds display capacity');
    }
    final release = reservePixels(width, height);
    _encoded += bytes;
    var active = true;
    return () {
      if (!active) return;
      active = false;
      release();
      _encoded -= bytes;
    };
  }

  int get loading => _loading;
  int get decodedBytes => _decoded;

  void Function() acquireLoad() {
    if (_loading >= maxLoading) {
      throw StateError('Image reader is busy; retry later');
    }
    _loading++;
    var active = true;
    return () {
      if (active) {
        active = false;
        _loading--;
      }
    };
  }

  void Function() reservePixels(int width, int height) {
    final pixels = width * height;
    if (width < 1 ||
        height < 1 ||
        width > maxDimension ||
        height > maxDimension ||
        pixels > maxPixels ||
        _decoded + pixels * 4 > maxDecodedBytes) {
      throw StateError('Image exceeds display capacity');
    }
    _decoded += pixels * 4;
    var active = true;
    return () {
      if (active) {
        active = false;
        _decoded -= pixels * 4;
      }
    };
  }
}

class NativeDecodedImage {
  NativeDecodedImage(this.image, this._release);
  ui.Image image;
  ui.Codec? _codec;
  void Function()? _extra;
  bool _decoding = false;
  int? _remaining;
  Duration delay = Duration.zero;
  bool get animated => _codec != null;

  void animate(ui.Codec codec, Duration duration, void Function() release) {
    _codec = codec;
    _extra = release;
    delay = duration;
    if (codec.repetitionCount >= 0) {
      _remaining = codec.frameCount * (codec.repetitionCount + 1) - 1;
    }
  }

  void _stop() {
    _codec?.dispose();
    _codec = null;
    _extra?.call();
    _extra = null;
  }

  Future<void> advance() async {
    final codec = _codec;
    if (codec == null) return;
    final budget = NativeImageBudget.shared;
    if (budget.loading >= NativeImageBudget.maxLoading) return;
    final finish = budget.acquireLoad();
    _decoding = true;
    try {
      final frame = await codec.getNextFrame();
      if (_disposed) {
        frame.image.dispose();
        return;
      }
      image.dispose();
      image = frame.image;
      delay = frame.duration;
      if (_remaining != null) {
        _remaining = _remaining! - 1;
        if (_remaining == 0) _stop();
      }
    } catch (_) {
      // Keep the last complete frame if a later frame is corrupt.
      _stop();
    } finally {
      _decoding = false;
      if (_disposed) _stop();
      finish();
    }
  }

  final void Function() _release;
  bool _disposed = false;
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    // Disposing a pending codec can suppress its completion callback.
    if (!_decoding) _stop();
    image.dispose();
    _release();
  }
}
