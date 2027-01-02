#pragma once
#include "panel.hpp"
#include <cstdint>
#include <memory>
namespace omochi {
// CPU pixels are shared by Qt and the ImGui renderer backend texture adapter.
extern "C" {
struct Pixels;
struct MediaPlayer;
struct MediaRequest;
MediaRequest *omochi_media_request_new();
void omochi_media_request_cancel(const MediaRequest *);
void omochi_media_request_free(MediaRequest *);
Pixels *omochi_image_decode_request(const MediaRequest *, Bytes url);
Pixels *omochi_image_decode(Bytes url);
Pixels *omochi_icon_decode(Bytes name, uint8_t r, uint8_t g, uint8_t b,
                           uint32_t size);
const uint8_t *omochi_image_data(const Pixels *);
uint32_t omochi_image_width(const Pixels *);
uint32_t omochi_image_height(const Pixels *);
void omochi_image_free(Pixels *);
MediaPlayer *omochi_player_new(Bytes url, bool video);
void omochi_player_free(MediaPlayer *);
bool omochi_player_failed(const MediaPlayer *);
bool omochi_player_started(const MediaPlayer *);
bool omochi_player_paused(const MediaPlayer *);
void omochi_player_pause(MediaPlayer *, bool pause);
double omochi_player_position(const MediaPlayer *);
double omochi_player_duration(const MediaPlayer *);
void omochi_player_seek(MediaPlayer *, double position);
bool omochi_player_dimensions(const MediaPlayer *, uint32_t *width,
                              uint32_t *height);
Pixels *omochi_player_frame(MediaPlayer *, uint32_t width, uint32_t height);
}

class Image {
  Pixels *pixels;

public:
  explicit Image(Pixels *pixels) : pixels(pixels) {}
  ~Image() { omochi_image_free(pixels); }
  Image(const Image &) = delete;
  Image &operator=(const Image &) = delete;
  const uint8_t *data() const { return omochi_image_data(pixels); }
  int width() const { return int(omochi_image_width(pixels)); }
  int height() const { return int(omochi_image_height(pixels)); }
};
inline std::shared_ptr<Image> own(Pixels *p) {
  return p ? std::make_shared<Image>(p) : nullptr;
}
inline std::shared_ptr<Image> load_image(const std::string &url) {
  return own(omochi_image_decode({url.data(), url.size()}));
}
inline std::shared_ptr<Image> load_image(const MediaRequest *request,
                                         const std::string &url) {
  return own(omochi_image_decode_request(request, {url.data(), url.size()}));
}
inline std::shared_ptr<Image> load_icon(const std::string &name, uint8_t r,
                                        uint8_t g, uint8_t b, uint32_t size) {
  return own(omochi_icon_decode({name.data(), name.size()}, r, g, b, size));
}
} // namespace omochi
