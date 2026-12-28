#pragma once
#include "catalog.hpp"
#include "media.hpp"
#include <imgui.h>
#ifdef __APPLE__
#include <OpenGL/gl.h>
#else
#include <GL/gl.h>
#endif
#include <array>
#include <condition_variable>
#include <future>
#include <map>
#include <mutex>
#include <queue>
#include <thread>

namespace omochi {
// OpenGL hosts get an uploader by default. Other ImGui backends can supply
// matching upload/delete callbacks when they mount their panel.
struct ImGuiTextures {
  ImTextureID (*upload)(ImTextureID previous, const Image &image);
  void (*release)(ImTextureID);
};
inline ImGuiTextures gl_textures() {
  return {[](ImTextureID old, const Image &image) -> ImTextureID {
            GLuint id = static_cast<GLuint>(old);
            GLint bound;
            glGetIntegerv(GL_TEXTURE_BINDING_2D, &bound);
            if (!id)
              glGenTextures(1, &id);
            glBindTexture(GL_TEXTURE_2D, id);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, image.width(),
                         image.height(), 0, GL_RGBA, GL_UNSIGNED_BYTE,
                         image.data());
            glBindTexture(GL_TEXTURE_2D, bound);
            return static_cast<ImTextureID>(id);
          },
          [](ImTextureID texture) {
            GLuint id = static_cast<GLuint>(texture);
            glDeleteTextures(1, &id);
          }};
}

// Decode off the host UI thread. A shared worker bounds simultaneous network
// requests and pending jobs. Removing an asset releases its queued task.
class ImageDecoder {
public:
  using Task = std::packaged_task<std::shared_ptr<Image>(const MediaRequest *)>;

private:
  std::mutex lock;
  std::condition_variable ready;
  std::queue<std::weak_ptr<Task>> tasks;
  bool done = false;
  std::unique_ptr<MediaRequest, decltype(&omochi_media_request_free)> request{
      omochi_media_request_new(), omochi_media_request_free};
  std::thread worker;
  ImageDecoder()
      : worker([this] {
          for (;;) {
            std::unique_lock<std::mutex> guard(lock);
            ready.wait(guard, [this] { return done || !tasks.empty(); });
            if (done)
              return;
            auto next = tasks.front().lock();
            tasks.pop();
            guard.unlock();
            if (next) {
              Task run(std::move(*next));
              run(request.get());
            }
          }
        }) {}

public:
  static ImageDecoder &instance() {
    static ImageDecoder decoder;
    return decoder;
  }
  ~ImageDecoder() {
    {
      std::lock_guard<std::mutex> guard(lock);
      done = true;
    }
    ready.notify_one();
    omochi_media_request_cancel(request.get());
    worker.join();
  }
  template <class F>
  std::future<std::shared_ptr<Image>> decode(std::shared_ptr<Task> &owner,
                                             F job) {
    std::lock_guard<std::mutex> guard(lock);
    if (tasks.size() >= 8)
      return {};
    owner = std::make_shared<Task>(std::move(job));
    auto result = owner->get_future();
    tasks.push(owner);
    ready.notify_one();
    return result;
  }
};

struct ImGuiAsset {
  std::shared_ptr<ImageDecoder::Task> decode_task;
  std::string source;
  std::future<std::shared_ptr<Image>> decoded;
  std::unique_ptr<MediaPlayer, decltype(&omochi_player_free)> player{
      nullptr, omochi_player_free};
  ImTextureID texture{};
  ImGuiTextures driver{};
  ImVec2 original{};
  int seen = -1;
  ~ImGuiAsset() {
    if (texture)
      driver.release(texture);
  }
  void update(const Image &image) {
    texture = driver.upload(texture, image);
    original = {float(image.width()), float(image.height())};
  }
  void paint(ImVec2 pos, ImVec2 size, const std::string &fit,
             bool round = false) const {
    if (!texture || size.x <= 0 || size.y <= 0)
      return;
    ImVec2 drawn = size;
    if (fit != "fill") {
      float scale = fit == "none" ? 1
                    : fit == "cover"
                        ? std::max(size.x / original.x, size.y / original.y)
                        : std::min(size.x / original.x, size.y / original.y);
      if (fit == "scaleDown")
        scale = std::min(1.f, scale);
      drawn = {original.x * scale, original.y * scale};
    }
    auto corner = [&](float box, float drawn) {
      return (drawn > box) ? (1.f - box / drawn) / 2.f : 0.f;
    };
    ImVec2 uv = {corner(size.x, drawn.x), corner(size.y, drawn.y)};
    ImVec2 min = {pos.x + std::max(0.f, (size.x - drawn.x) / 2),
                  pos.y + std::max(0.f, (size.y - drawn.y) / 2)};
    ImVec2 max = {min.x + std::min(drawn.x, size.x),
                  min.y + std::min(drawn.y, size.y)};
    ImGui::GetWindowDrawList()->AddImageRounded(
        texture, min, max, uv, {1 - uv.x, 1 - uv.y}, IM_COL32_WHITE,
        round ? std::min(size.x, size.y) / 2 : 0);
  }
};

struct ImGuiMount {
  std::optional<std::size_t> revision;
  std::string rejected_key, edit_error;
  Json::Value tree, theme, header;
  int seen = -1;
  std::map<std::string, ImGuiAsset> assets;
  struct Local {
    std::string filter;
    int tab = 0;
    int seen = -1;
  };
  std::map<std::string, Local> state;
  ImGuiAsset &asset(const std::string &key, const std::string &source,
                    ImGuiTextures textures) {
    auto it = assets.find(key);
    if (it != assets.end() && (it->second.source != source ||
                               it->second.driver.upload != textures.upload ||
                               it->second.driver.release != textures.release))
      assets.erase(it);
    auto &result = assets[key];
    if (result.seen < 0)
      result.source = source;
    result.driver = textures;
    return result;
  }
};
class ImGuiMounts {
public:
  std::map<ImGuiID, ImGuiMount> views;
};
template <typename T>
inline void prune(std::map<std::string, T> &entries, int frame) {
  for (auto it = entries.begin(); it != entries.end();)
    if (it->second.seen != frame)
      it = entries.erase(it);
    else
      ++it;
}
} // namespace omochi
