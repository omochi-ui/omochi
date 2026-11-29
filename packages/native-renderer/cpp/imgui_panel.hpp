#pragma once
#include "panel.hpp"
#include <imgui.h>
#include <optional>
#include <unordered_map>
namespace omochi {
// ImGui treats the suffix starting at the last "###" as widget identity, even
// for a length-delimited PushID. Hex encoding preserves every source byte.
inline void push_panel_id(std::string_view id) {
  constexpr char hex[] = "0123456789abcdef";
  std::string encoded;
  encoded.reserve(id.size() * 2);
  for (unsigned char c : id) {
    encoded.push_back(hex[c >> 4]);
    encoded.push_back(hex[c & 15]);
  }
  ImGui::PushID(encoded.c_str());
}

// Draw into the host's current ImGui window and return the Action produced this
// frame. When mounting the same panel and surface twice in one window, wrap
// each call in its own stable ImGui::PushID/PopID scope.
inline std::optional<std::string> draw(Panel &panel,
                                       const std::string &surface) {
  std::optional<std::string> action;
  ImGui::PushID(&panel);
  push_panel_id(surface);
  std::unordered_map<std::string, int> occurrences;
  for (const auto &item : panel.items(surface)) {
    if (!item.button) {
      ImGui::TextUnformatted(item.label.data(),
                             item.label.data() + item.label.size());
      continue;
    }
    // Use an explicit ID and draw the label separately: dynamic text (including
    // ##) must not become widget identity or trigger ImGui's hidden-label
    // convention.
    push_panel_id(item.id);
    ImGui::PushID(occurrences[item.id]++);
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
    ImGui::PopID();
  }
  ImGui::PopID();
  ImGui::PopID();
  return action;
}
} // namespace omochi
