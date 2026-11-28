#include "imgui_panel.hpp"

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
  ImGui::DestroyContext();
  return first != 0 && first != second && first != third ? 0 : 1;
}
