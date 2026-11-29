#include "imgui_panel.hpp"
#include "fixture.hpp"
#include <array>

// Render one A2UI button at a time, recording the actual ID from ImGui.
static ImGuiID button_id(omochi::Panel &panel, std::string surface,
                         std::string id) {
  panel.apply(
      R"({"version":"v0.9","updateComponents":{"surfaceId":")" + surface +
      R"(","components":[{"id":"root","component":"Column","children":[")" +
      id + R"("]},{"id":")" + id +
      R"(","component":"Button","child":"label","action":{"event":{"name":"run"}}},{"id":"label","component":"Text","text":"Run"}]}})");
  omochi::draw(panel, surface);
  return ImGui::GetItemID();
}

static bool clicks_reach_their_mount() {
  omochi::Panel panel;
  for (const char *message : fixture::initial)
    panel.apply(message);
  const std::array<const char *, 2> mounts{"sidebar", "inspector"};
  std::array<ImVec2, 2> centers{};
  std::vector<std::string> activated;
  auto frame = [&] {
    ImGui::NewFrame();
    ImGui::SetNextWindowPos({0, 0});
    ImGui::SetNextWindowSize(ImGui::GetIO().DisplaySize);
    ImGui::Begin("Repeated mounts");
    for (std::size_t i = 0; i < mounts.size(); ++i) {
      ImGui::PushID(mounts[i]);
      if (omochi::draw(panel, "main"))
        activated.emplace_back(mounts[i]);
      const auto min = ImGui::GetItemRectMin();
      const auto max = ImGui::GetItemRectMax();
      centers[i] = {(min.x + max.x) / 2, (min.y + max.y) / 2};
      ImGui::PopID();
    }
    ImGui::End();
    ImGui::Render();
  };
  frame();
  auto &io = ImGui::GetIO();
  for (std::size_t i = 0; i < mounts.size(); ++i) {
    io.AddMousePosEvent(centers[i].x, centers[i].y);
    frame();
    io.AddMouseButtonEvent(0, true);
    frame();
    io.AddMouseButtonEvent(0, false);
    frame();
    if (activated != std::vector<std::string>{mounts[i]})
      return false;
    activated.clear();
  }
  return true;
}

int main() {
  ImGui::CreateContext();
  auto &io = ImGui::GetIO();
  io.IniFilename = nullptr;
  io.DisplaySize = {400, 300};
  unsigned char *pixels;
  int width, height;
  io.Fonts->GetTexDataAsRGBA32(&pixels, &width, &height);
  ImGui::NewFrame();
  ImGui::Begin("Host");
  omochi::Panel panel;
  for (std::string surface : {"a###main", "b###main"})
    panel.apply(
        R"({"version":"v0.9","createSurface":{"surfaceId":")" + surface +
        R"(","catalogId":"https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json"}})");
  auto first = button_id(panel, "a###main", "approve###decision");
  auto second = button_id(panel, "a###main", "reject###decision");
  auto third = button_id(panel, "b###main", "approve###decision");
  ImGui::End();
  ImGui::Render();
  const bool routed = clicks_reach_their_mount();
  ImGui::DestroyContext();
  return first != 0 && first != second && first != third && routed ? 0 : 1;
}
