#pragma once
#include "panel.hpp"
#include <imgui.h>
#include <optional>
namespace omochi {
// Draw into the host's current ImGui window and return the Action produced this
// frame.
inline std::optional<std::string> draw(Panel &panel,
                                       const std::string &surface) {
  std::optional<std::string> action;
  ImGui::PushID(&panel);
  ImGui::PushID(surface.data(), surface.data() + surface.size());
  for (const auto &item : panel.items(surface)) {
    if (!item.button) {
      ImGui::TextUnformatted(item.label.data(),
                             item.label.data() + item.label.size());
      continue;
    }
    // Use an explicit ID and draw the label separately: dynamic text (including
    // ##) must not become widget identity or trigger ImGui's hidden-label
    // convention.
    ImGui::PushID(item.id.data(), item.id.data() + item.id.size());
    auto *end = item.label.data() + item.label.size();
    auto size = ImGui::CalcTextSize(item.label.data(), end);
    auto pad = ImGui::GetStyle().FramePadding;
    ImGui::BeginDisabled(!panel.can_activate(surface, item.id));
    if (ImGui::Button("##action", {size.x + 2 * pad.x, size.y + 2 * pad.y}))
      action = panel.action(surface, item.id);
    auto pos = ImGui::GetItemRectMin();
    ImGui::GetWindowDrawList()->AddText({pos.x + pad.x, pos.y + pad.y},
                                        ImGui::GetColorU32(ImGuiCol_Text),
                                        item.label.data(), end);
    ImGui::EndDisabled();
    ImGui::PopID();
  }
  ImGui::PopID();
  ImGui::PopID();
  return action;
}
} // namespace omochi
