#pragma once
#include "imgui_media.hpp"
#include <cctype>
#include <cmath>
#include <cstdio>
#include <imgui.h>
#include <limits>
#include <misc/cpp/imgui_stdlib.h>

namespace omochi {
inline void push_panel_id(std::string_view id) {
  // "###" resets the ImGui hash even in length-delimited IDs.
  constexpr char hex[] = "0123456789abcdef";
  std::string encoded;
  encoded.reserve(id.size() * 2);
  for (unsigned char c : id) {
    encoded.push_back(hex[c >> 4]);
    encoded.push_back(hex[c & 15]);
  }
  ImGui::PushID(encoded.c_str());
}

// Core has already projected bounds onto the editor's clock. Changing
// one calendar field can put the remaining fields outside a short range.
// A date-only limit leaves the time intact. Daily limits have no date.
inline std::string calendar_edit(std::string wall, const Json::Value &clock) {
  for (const auto *edge : {"min", "max"}) {
    auto limit = str(clock, edge);
    if (limit.size() < 10 || limit.size() > wall.size())
      continue;
    const int order = wall.compare(0, limit.size(), limit);
    if (edge == std::string_view("min") ? order < 0 : order > 0)
      wall.replace(0, limit.size(), limit);
  }
  return wall;
}

class ImGuiTree {
  Panel &panel;
  const std::string &surface;
  ImGuiMount &mount;
  ImGuiTextures textures;
  std::optional<ImVec4> primary;
  int frame = ImGui::GetFrameCount();
  std::optional<std::string> action;
  using Node = Json::Value;
  float line = ImGui::GetFrameHeight(), gap = ImGui::GetStyle().ItemSpacing.y;
  std::map<std::pair<const Node *, float>, ImVec2> measured;
  static bool horizontal(const Node &node) {
    return node["kind"] == "Row" ||
           (node["kind"] == "List" &&
            node["props"]["direction"] == "horizontal");
  }
  static ImVec2 shifted(ImVec2 pos, float x, float y) {
    return {pos.x + x, pos.y + y};
  }
  static float component(ImVec2 v, bool x) { return x ? v.x : v.y; }
  static ImVec2 axes(float main, float cross, bool row) {
    return row ? ImVec2(main, cross) : ImVec2(cross, main);
  }
  static ImVec2 text_size(const std::string &s, float wrap = -1) {
    return ImGui::CalcTextSize(s.data(), s.data() + s.size(), false, wrap);
  }
  static void text(const std::string &s) {
    ImGui::TextUnformatted(s.data(), s.data() + s.size());
  }
  // Wrap the complete label so a change of style never creates a line break.
  static void styled_text(const Node &node, ImVec2 origin, float width) {
    const auto label = visible_text(node);
    const auto &runs = node["textRuns"];
    ImGui::PushFont(nullptr, ImGui::GetStyle().FontSizeBase *
                                 text_scale(str(node["props"], "variant")));
    auto *font = ImGui::GetFont();
    auto *draw = ImGui::GetWindowDrawList();
    const float size = ImGui::GetFontSize();
    const auto color = ImGui::GetColorU32(ImGuiCol_Text);
    const char *begin = label.data(), *end = begin + label.size();
    Json::ArrayIndex index = 0;
    const char *run_end =
        runs.empty() ? end : begin + str(runs[0u], "text").size();
    const char *newline = std::find(begin, end, '\n');
    for (const char *line = begin; line < end; origin.y += size) {
      const char *stop = font->CalcWordWrapPosition(size, line, newline, width);
      ImVec2 pos = origin;
      for (const char *part = line; part < stop;) {
        while (part >= run_end && index + 1 < runs.size())
          run_end += str(runs[++index], "text").size();
        auto next = std::min(run_end, stop);
        const auto &run = runs[index];
        auto advance = font->CalcTextSizeA(size, FLT_MAX, 0, part, next).x;
        if (flag(run, "code"))
          draw->AddRectFilled(pos, {pos.x + advance, pos.y + size},
                              ImGui::GetColorU32(ImGuiCol_FrameBg));
        auto first = draw->VtxBuffer.Size;
        draw->AddText(font, size, pos, color, part, next);
        if (flag(run, "bold"))
          draw->AddText(font, size, {pos.x + 1, pos.y}, color, part, next);
        if (flag(run, "italic"))
          for (int i = first; i < draw->VtxBuffer.Size; ++i)
            draw->VtxBuffer[i].pos.x +=
                (pos.y + size - draw->VtxBuffer[i].pos.y) * .18f;
        if (flag(run, "strike"))
          draw->AddLine({pos.x, pos.y + size / 2},
                        {pos.x + advance, pos.y + size / 2}, color);
        pos.x += advance;
        part = next;
      }
      line = stop;
      if (line == newline && line < end) {
        ++line;
        newline = std::find(line, end, '\n');
      } else
        while (line < end && (*line == ' ' || *line == '\t'))
          ++line;
    }
    ImGui::PopFont();
  }
  static float image_height(const Node &p) {
    auto v = str(p, "variant");
    return v == "icon"           ? 24
           : v == "avatar"       ? 40
           : v == "smallFeature" ? 100
           : v == "largeFeature" ? 400
                                 : 200;
  }
  static bool field_label(const Node &n) {
    return n["kind"] != "CheckBox" && !str(n["props"], "label").empty();
  }
  bool rejected(const Node &n) const {
    return !mount.rejected_key.empty() && mount.rejected_key == str(n, "key");
  }
  ImVec2 measure(const Node &n, float w) {
    w = std::max(1.f, w);
    auto key = std::make_pair(&n, w);
    if (auto it = measured.find(key); it != measured.end())
      return it->second;
    auto s = intrinsic(n, w);
    if (field_label(n))
      s.y += line;
    s.y +=
        (n["errors"].size() + n["notices"].size() + rejected(n)) * (line + gap);
    return measured.emplace(key, s).first->second;
  }
  ImVec2 intrinsic(const Node &n, float w) {
    const auto &p = n["props"], &c = n["children"];
    auto k = str(n, "kind");
    if (k.empty() || k == "Missing")
      return {};
    if (k == "Row" || k == "Column" || k == "List") {
      bool row = horizontal(n);
      float main = 0, cross = 0;
      int count = 0;
      for (const auto &child : c) {
        auto sz = measure(child, w);
        main += component(sz, row);
        cross = std::max(cross, component(sz, !row));
        ++count;
      }
      main += std::max(0, count - 1) * gap;
      if (k == "List")
        return row ? ImVec2(w, cross + ImGui::GetStyle().ScrollbarSize + gap)
                   : ImVec2(w, std::min(main, 240.f));
      auto sz = axes(main, cross, row);
      sz.x = std::min(sz.x, w);
      return sz;
    }
    if (k == "Card" || k == "Button" || k == "Modal") {
      auto pad = k == "Card"    ? 12.f
                 : k == "Modal" ? 0.f
                                : ImGui::GetStyle().FramePadding.x;
      auto sz = measure(c[0u], std::max(1.f, w - 2 * pad));
      return {std::min(w, sz.x + 2 * pad),
              std::max(line, sz.y + 2 * (k == "Button"
                                             ? ImGui::GetStyle().FramePadding.y
                                             : pad))};
    }
    if (k == "Tabs") {
      float height = 0;
      for (const auto &child : c)
        height = std::max(height, measure(child, w).y);
      return {w, line + gap + height};
    }
    if (k == "Text") {
      ImGui::PushFont(nullptr, ImGui::GetStyle().FontSizeBase *
                                   text_scale(str(p, "variant")));
      auto sz = text_size(visible_text(n), w);
      ImGui::PopFont();
      return sz;
    }
    if (k == "Icon")
      return {24, 24};
    if (k == "Image") {
      float h = image_height(p);
      return {h <= 100 ? std::min(w, h) : w, h};
    }
    if (k == "Video")
      return {w, std::max(60.f, std::min(w * .5625f, 360.f)) + line + gap};
    if (k == "Divider")
      return p["axis"] == "vertical" ? ImVec2(1, line) : ImVec2(w, 1);
    if (k == "ChoicePicker") {
      float used = 0, h = 0;
      bool chips = p["displayStyle"] == "chips";
      for (const auto &o : p["options"]) {
        auto width = text_size(str(o, "label")).x + 16;
        if (!chips || used == 0 || used + width > w) {
          h += line + gap;
          used = 0;
        }
        used += width + gap;
      }
      return {w, h + (flag(p, "filterable") ? line + gap : 0)};
    }
    if (k == "CheckBox")
      return {std::min(w, line + gap + text_size(str(p, "label")).x), line};
    if (k == "TextField" && p["variant"] == "longText")
      return {w, line * 4};
    return {w, line};
  }
  void edit(const Node &n, const Json::Value &value) {
    if (!panel.edit_instance(surface, str(n, "key"), json_wire(value))) {
      mount.rejected_key = str(n, "key");
      mount.edit_error = panel.edit_error();
    }
  }
  void layout(const Node &n, ImVec2 pos, ImVec2 size, bool scroll = false) {
    auto &c = n["children"], &p = n["props"];
    bool row = horizontal(n);
    std::vector<ImVec2> sizes;
    std::vector<double> weights;
    auto align = str(p, "align", "stretch"),
         justify = str(p, "justify", "start");
    float natural = 0;
    double sum = 0;
    int visible = 0;
    for (const auto &child : c) {
      auto s = measure(child, size.x);
      sizes.push_back(s);
      auto weight = std::max(0., number(child["props"], "weight"));
      sum += weight;
      weights.push_back(weight);
      if (child["kind"] != "Missing") {
        natural += component(s, row);
        ++visible;
      }
    }
    float extent = component(size, row),
          space =
              std::max(0.f, extent - natural - std::max(0, visible - 1) * gap);
    float offset = 0, between = gap;
    if (sum == 0 && !scroll) {
      if (justify == "center")
        offset = space / 2;
      if (justify == "end")
        offset = space;
      if (justify == "spaceBetween" && visible > 1)
        between += space / (visible - 1);
      if (justify == "spaceAround" && visible) {
        offset = space / (2 * visible);
        between += 2 * offset;
      }
      if (justify == "spaceEvenly" && visible) {
        offset = space / (visible + 1);
        between += offset;
      }
    }
    for (Json::ArrayIndex i = 0; i < c.size(); ++i) {
      if (c[i]["kind"] == "Missing")
        continue;
      float main = component(sizes[i], row);
      if (row && !scroll && natural > 0 &&
          natural + std::max(0, visible - 1) * gap > extent)
        main *=
            std::max(1.f, extent - std::max(0, visible - 1) * gap) / natural;
      if (sum > 0)
        main += space * weights[i] / sum;
      else if (justify == "stretch" && visible)
        main += space / visible;
      float cross = row ? measure(c[i], main).y : component(sizes[i], !row),
            available = component(size, !row);
      if (align == "stretch")
        cross = available;
      float extra = std::max(0.f, available - cross),
            inset = align == "end"      ? extra
                    : align == "center" ? extra / 2
                                        : 0;
      auto delta = axes(offset, inset, row);
      paint(c[i], shifted(pos, delta.x, delta.y), axes(main, cross, row));
      offset += main + between;
    }
  }
  void visual(const Node &n, ImVec2 pos, ImVec2 size, bool poster = false) {
    auto &p = n["props"];
    bool icon = n["kind"] == "Icon";
    auto rgba =
        ImGui::ColorConvertFloat4ToU32(ImGui::GetStyleColorVec4(ImGuiCol_Text));
    auto input =
        icon ? json_wire(p["name"]) : str(p, poster ? "posterUrl" : "url");
    auto &asset = mount.asset(
        view_key(n) + (poster ? "#poster" : ""),
        (icon ? "icon:" + std::to_string(rgba) + ":" : "image:") + input,
        textures);
    if (!asset.decode_task && !input.empty()) {
      asset.decoded = ImageDecoder::instance().decode(
          asset.decode_task,
          [icon, rgba, input = std::move(input)](const MediaRequest *request) {
            return icon ? load_icon(input, rgba >> IM_COL32_R_SHIFT,
                                    rgba >> IM_COL32_G_SHIFT,
                                    rgba >> IM_COL32_B_SHIFT, 24)
                        : load_image(request, input);
          });
    }
    asset.seen = frame;
    if (asset.decoded.valid() && asset.decoded.wait_for(std::chrono::seconds(
                                     0)) == std::future_status::ready)
      if (auto pixels = asset.decoded.get())
        asset.update(*pixels);
    asset.paint(
        pos, size,
        icon || poster
            ? "contain"
            : str(p, "fit", p["variant"] == "header" ? "cover" : "fill"),
        p["variant"] == "avatar");
    ImGui::Dummy(size);
  }
  void playback(const Node &n, ImVec2 pos, ImVec2 size) {
    const auto &p = n["props"];
    bool video = n["kind"] == "Video";
    auto url = str(p, "url");
    auto &asset =
        mount.asset(view_key(n), (video ? "video:" : "audio:") + url, textures);
    if (asset.seen < 0 && !url.empty())
      asset.player.reset(omochi_player_new({url.data(), url.size()}, video));
    asset.seen = frame;
    auto *player = asset.player.get();
    if (player && omochi_player_failed(player)) {
      text("Media unavailable");
      return;
    }
    if (video && player) {
      ImVec2 screen = {size.x, std::max(1.f, size.y - line - gap)};
      float scale = std::min({1.f, 1280.f / screen.x, 720.f / screen.y});
      uint32_t w = 0, h = 0;
      bool poster = !str(p, "posterUrl").empty();
      bool show_video = !poster || omochi_player_started(player);
      if (show_video && omochi_player_dimensions(player, &w, &h) && w && h) {
        scale = std::min({scale * screen.x / w, scale * screen.y / h, 1.f});
        if (auto next = own(
                omochi_player_frame(player, std::max(1u, uint32_t(w * scale)),
                                    std::max(1u, uint32_t(h * scale)))))
          asset.update(*next);
      }
      if (poster && (!show_video || !asset.texture)) {
        visual(n, pos, screen, true);
      } else {
        asset.paint(pos, screen, "contain");
        ImGui::Dummy(screen);
      }
    }
    if (!player) {
      if (!url.empty())
        text("Media unavailable");
      return;
    }
    bool paused = omochi_player_paused(player);
    if (ImGui::Button(paused ? "Play" : "Pause"))
      omochi_player_pause(player, !paused);
    ImGui::SameLine();
    double position = omochi_player_position(player),
           duration = omochi_player_duration(player), zero = 0;
    ImGui::SetNextItemWidth(std::max(1.f, size.x - 65.f));
    ImGui::BeginDisabled(!(duration > 0));
    if (ImGui::SliderScalar("##position", ImGuiDataType_Double, &position,
                            &zero, &duration, "%.1f s"))
      omochi_player_seek(player, position);
    ImGui::EndDisabled();
  }
  void button(const Node &n, ImVec2 pos, ImVec2 size, bool modal) {
    auto &p = n["props"], &c = n["children"];
    if (c.empty() || c[0u]["kind"] == "Missing")
      return;
    auto variant = str(p, "variant");
    if (modal)
      variant = str(c[0u]["props"], "variant");
    ImVec4 bg =
        primary.value_or(ImGui::GetStyleColorVec4(ImGuiCol_ButtonActive));
    if (variant == "primary") {
      ImGui::PushStyleColor(ImGuiCol_Button, bg);
    }
    if (variant == "borderless") {
      ImGui::PushStyleColor(ImGuiCol_Button, ImVec4(0, 0, 0, 0));
    }
    ImGui::BeginDisabled(!modal && !flag(n, "enabled"));
    bool clicked = ImGui::Button("##action", size);
    if (clicked) {
      if (modal)
        ImGui::OpenPopup("##dialog");
      else if (auto wire = panel.activate_instance(surface, str(n, "key")))
        action = std::move(wire);
    }
    const auto &child =
        modal && c[0u]["kind"] == "Button" ? c[0u]["children"][0u] : c[0u];
    if (variant == "primary") {
      float fg = bg.x * .299f + bg.y * .587f + bg.z * .114f > .55f ? 0 : 1;
      ImGui::PushStyleColor(ImGuiCol_Text, ImVec4(fg, fg, fg, 1));
    }
    auto sz = measure(child, std::max(1.f, size.x - 8));
    auto origin = shifted(pos, std::max(0.f, (size.x - sz.x) / 2),
                          std::max(0.f, (size.y - sz.y) / 2));
    if (child["kind"] == "Text") {
      if (variant == "primary") {
        auto tint = ImGui::GetStyleColorVec4(ImGuiCol_Text);
        tint.w = .12f;
        ImGui::PushStyleColor(ImGuiCol_FrameBg, tint);
      }
      styled_text(child, origin, std::max(1.f, size.x - 8));
      if (variant == "primary")
        ImGui::PopStyleColor();
    } else {
      ImGui::PushStyleVar(ImGuiStyleVar_DisabledAlpha, 1.f);
      ImGui::BeginDisabled();
      paint(child, origin, sz);
      ImGui::EndDisabled();
      ImGui::PopStyleVar();
    }
    if (variant == "primary")
      ImGui::PopStyleColor();
    ImGui::EndDisabled();
    if (variant == "primary" || variant == "borderless")
      ImGui::PopStyleColor();
    if (modal && ImGui::BeginPopupModal("##dialog", nullptr,
                                        ImGuiWindowFlags_AlwaysAutoResize)) {
      auto avail = std::min(ImGui::GetIO().DisplaySize.x * .8f, 440.f);
      auto content = measure(c[1u], avail);
      paint(c[1u], ImGui::GetCursorScreenPos(), {avail, content.y});
      if (ImGui::Button("Close"))
        ImGui::CloseCurrentPopup();
      ImGui::EndPopup();
    }
  }
  void choices(const Node &n, ImVec2 pos, float width) {
    const auto &p = n["props"];
    auto &local = mount.state[view_key(n)];
    local.seen = frame;
    if (flag(p, "filterable")) {
      ImGui::SetNextItemWidth(width);
      ImGui::InputTextWithHint("##filter", "Filter options", &local.filter);
    }
    bool multiple = p["variant"] == "multipleSelection",
         chips = p["displayStyle"] == "chips", first = true;
    for (const auto &o : p["options"]) {
      auto label = str(o, "label"), value = str(o, "value");
      if (flag(p, "filterable") && !local.filter.empty() &&
          std::search(label.begin(), label.end(), local.filter.begin(),
                      local.filter.end(), [](unsigned char a, unsigned char b) {
                        return std::tolower(a) == std::tolower(b);
                      }) == label.end())
        continue;
      push_panel_id(value);
      bool checked = selected(p["value"], value), clicked;
      if (chips) {
        auto widthNeeded =
            text_size(label).x + 2 * ImGui::GetStyle().FramePadding.x;
        if (!first &&
            ImGui::GetItemRectMax().x + gap + widthNeeded <= pos.x + width)
          ImGui::SameLine();
        if (checked)
          ImGui::PushStyleColor(
              ImGuiCol_Button, ImGui::GetStyleColorVec4(ImGuiCol_ButtonActive));
        clicked = ImGui::Button("##chip", {widthNeeded, line});
        auto xy = ImGui::GetItemRectMin();
        ImGui::GetWindowDrawList()->AddText(
            shifted(xy, ImGui::GetStyle().FramePadding.x,
                    ImGui::GetStyle().FramePadding.y),
            ImGui::GetColorU32(ImGuiCol_Text), label.data(),
            label.data() + label.size());
        if (checked)
          ImGui::PopStyleColor();
      } else {
        clicked = multiple ? ImGui::Checkbox("##choice", &checked)
                           : ImGui::RadioButton("##choice", checked);
        ImGui::SameLine();
        text(label);
        clicked = clicked || ImGui::IsItemClicked();
      }
      if (clicked)
        edit(n, choose(p, value, multiple));
      ImGui::PopID();
      first = false;
    }
  }
  void datetime(const Node &n, float width) {
    const auto &p = n["props"];
    bool t = flag(p, "enableTime"), d = flag(p, "enableDate");
    if (!d && !t)
      return;
    const auto &clock = n["clock"];
    auto wire = str(clock, clock["value"].isNull() ? "start" : "value");
    int y = 2000, m = 1, day = 1, h = 0, min = 0, s = 0;
    if (d) {
      std::sscanf(wire.c_str(), "%d-%d-%d", &y, &m, &day);
    }
    if (t) {
      auto split = wire.find('T');
      if (!d || split != wire.npos)
        std::sscanf(wire.c_str() + (d ? split + 1 : 0), "%d:%d:%d", &h, &min,
                    &s);
    }
    bool changed = false, first = true;
    float cell = std::max(15.f, (width - gap * ((d && t ? 6 : 3) - 1)) /
                                    (d && t ? 6 : 3));
    auto part = [&](const char *id, int &value, int low, int high,
                    const char *format) {
      if (!first)
        ImGui::SameLine(0, gap);
      first = false;
      ImGui::SetNextItemWidth(cell);
      changed |= ImGui::DragInt(id, &value, 1.f, low, high, format,
                                ImGuiSliderFlags_AlwaysClamp);
      ImGui::SetItemTooltip("%s", id + 2);
    };
    if (d) {
      part("##Year", y, 1, 9999, "%04d");
      part("##Month", m, 1, 12, "%02d");
      int days[] = {31, 28 + (y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)),
                    31, 30,
                    31, 30,
                    31, 31,
                    30, 31,
                    30, 31};
      int last = days[std::clamp(m, 1, 12) - 1];
      day = std::clamp(day, 1, last);
      part("##Day", day, 1, last, "%02d");
    }
    if (t) {
      part("##Hour", h, 0, 23, "%02d");
      part("##Minute", min, 0, 59, "%02d");
      part("##Second", s, 0, 59, "%02d");
    }
    if (changed) {
      char date[32], time[32];
      std::snprintf(date, sizeof(date), "%04d-%02d-%02d", y, m, day);
      std::snprintf(time, sizeof(time), "%02d:%02d:%02d", h, min, s);
      std::string v = d ? date : "";
      if (t) {
        if (d)
          v += "T";
        v += time;
      }
      if (d && v.compare(0, 10, wire, 0, 10) != 0)
        v = calendar_edit(v, clock);
      if (t)
        v += str(clock, "suffix");
      edit(n, v);
    }
  }
  void paint(const Node &n, ImVec2 pos, ImVec2 size) {
    if (n.isNull() || n["kind"] == "Missing")
      return;
    size.x = std::max(1.f, size.x);
    size.y = std::max(1.f, size.y);
    auto k = str(n, "kind");
    const auto &p = n["props"], &c = n["children"];
    push_panel_id(view_key(n));
    ImGui::SetCursorScreenPos(pos);
    if (field_label(n)) {
      text(str(p, "label"));
      pos.y += line;
      size.y = std::max(1.f, size.y - line);
      ImGui::SetCursorScreenPos(pos);
    }
    size.y = std::max(
        1.f, size.y - (n["errors"].size() + n["notices"].size() + rejected(n)) *
                          (line + gap));
    if (k == "Row" || k == "Column") {
      layout(n, pos, size);
    } else if (k == "List") {
      auto horizontalScroll = horizontal(n);
      if (ImGui::BeginChild(
              "##list", size, 0,
              horizontalScroll ? ImGuiWindowFlags_HorizontalScrollbar : 0)) {
        auto available = ImGui::GetContentRegionAvail();
        layout(n, ImGui::GetCursorScreenPos(), available, true);
      }
      ImGui::EndChild();
    } else if (k == "Card") {
      ImGui::GetWindowDrawList()->AddRect(pos, shifted(pos, size.x, size.y),
                                          ImGui::GetColorU32(ImGuiCol_Border),
                                          8.f);
      paint(c[0u], shifted(pos, 12, 12), {size.x - 24, size.y - 24});
    } else if (k == "Button" || k == "Modal") {
      button(n, pos, size, k == "Modal");
    } else if (k == "Tabs") {
      auto &local = mount.state[view_key(n)];
      local.seen = frame;
      local.tab = std::clamp(local.tab, 0, std::max(0, int(c.size()) - 1));
      for (Json::ArrayIndex i = 0; i < c.size(); i++) {
        ImGui::PushID(int(i));
        if (i)
          ImGui::SameLine();
        auto title = str(p["tabs"][i], "title");
        if (int(i) == local.tab)
          ImGui::PushStyleColor(
              ImGuiCol_Button, ImGui::GetStyleColorVec4(ImGuiCol_ButtonActive));
        bool hit = ImGui::Button("##tab", {text_size(title).x + 12, line});
        if (int(i) == local.tab)
          ImGui::PopStyleColor();
        auto min = ImGui::GetItemRectMin();
        ImGui::GetWindowDrawList()->AddText(
            shifted(min, 6, ImGui::GetStyle().FramePadding.y),
            ImGui::GetColorU32(ImGuiCol_Text), title.data(),
            title.data() + title.size());
        if (hit)
          local.tab = int(i);
        ImGui::PopID();
      }
      if (!c.empty())
        paint(c[unsigned(local.tab)], shifted(pos, 0, line + gap),
              {size.x, size.y - line - gap});
    } else if (k == "Text") {
      styled_text(n, pos, size.x);
      ImGui::Dummy(intrinsic(n, size.x));
    } else if (k == "Icon" || k == "Image") {
      visual(n, pos, size);
    } else if (k == "Video" || k == "AudioPlayer") {
      playback(n, pos, size);
    } else if (k == "Divider") {
      bool vertical = p["axis"] == "vertical";
      ImGui::GetWindowDrawList()->AddLine(
          pos, shifted(pos, vertical ? 0 : size.x, vertical ? size.y : 0),
          ImGui::GetColorU32(ImGuiCol_Separator));
      ImGui::Dummy(size);
    } else if (k == "TextField") {
      auto v = str(p, "value");
      ImGui::SetNextItemWidth(size.x);
      auto hint = str(p, "placeholder");
      bool changed =
          p["variant"] == "longText"
              ? ImGui::InputTextMultiline("##value", &v, size)
              : ImGui::InputTextWithHint(
                    "##value", hint.c_str(), &v,
                    p["variant"] == "obscured" ? ImGuiInputTextFlags_Password
                    : p["variant"] == "number"
                        ? ImGuiInputTextFlags_CharsScientific
                        : 0);
      // ImGui has no multiline InputTextWithHint overload.
      if (p["variant"] == "longText" && v.empty() && !hint.empty()) {
        const auto padding = ImGui::GetStyle().FramePadding;
        auto *draw = ImGui::GetWindowDrawList();
        draw->PushClipRect(pos, shifted(pos, size.x, size.y), true);
        draw->AddText(shifted(pos, padding.x, padding.y),
                      ImGui::GetColorU32(ImGuiCol_TextDisabled), hint.c_str());
        draw->PopClipRect();
      }
      if (changed)
        edit(n, v);
    } else if (k == "CheckBox") {
      bool checked = flag(p, "value");
      if (ImGui::Checkbox("##value", &checked))
        edit(n, checked);
      ImGui::SameLine();
      text(str(p, "label"));
      if (ImGui::IsItemClicked())
        edit(n, !checked);
    } else if (k == "Slider") {
      double v = number(p, "value"), lo = number(p, "min"),
             hi = number(p, "max", 1);
      ImGui::SetNextItemWidth(size.x);
      const bool stepped = p.isMember("steps");
      const double previous = v;
      ImGuiSliderFlags flags = ImGuiSliderFlags_AlwaysClamp;
      if (stepped)
        flags |= ImGuiSliderFlags_NoRoundToFormat;
      if (hi >= lo &&
          ImGui::SliderScalar("##value", ImGuiDataType_Double, &v, &lo, &hi,
                              stepped ? "%.12g" : "%.3f", flags)) {
        // ImGui normally nudges a floating-point slider by 1% of its
        // range. The shared grid would round that back to the same tick.
        if (stepped && !ImGui::IsMouseDown(ImGuiMouseButton_Left) &&
            !ImGui::GetIO().WantTextInput) {
          const int direction = int(ImGui::IsKeyDown(ImGuiKey_RightArrow)) -
                                int(ImGui::IsKeyDown(ImGuiKey_LeftArrow));
          if (direction)
            v = std::clamp(previous +
                               direction * ((hi - lo) / number(p, "steps")),
                           lo, hi);
        }
        edit(n, v);
      }
    } else if (k == "ChoicePicker") {
      choices(n, pos, size.x);
    } else if (k == "DateTimeInput") {
      datetime(n, size.x);
    }
    auto name = str(p["accessibility"], "label"),
         desc = str(p["accessibility"], "description");
    if (desc.empty())
      desc = str(p, "description");
    if (!desc.empty() && !name.empty())
      name += '\n';
    name += desc;
    if (!name.empty() &&
        ImGui::IsItemHovered(ImGuiHoveredFlags_AllowWhenDisabled))
      ImGui::SetTooltip("%s", name.c_str());
    if (rejected(n))
      text(mount.edit_error);
    for (auto &error : n["errors"]) {
      if (error.isString())
        text(error.asString());
    }
    for (const auto &notice : n["notices"])
      text(str(notice, "message"));
    ImGui::PopID();
  }

public:
  ImGuiTree(Panel &panel, const std::string &surface, ImGuiMount &mount,
            ImGuiTextures textures, const Node &theme)
      : panel(panel), surface(surface), mount(mount), textures(textures) {
    auto color = str(theme, "primaryColor");
    unsigned int rgb;
    if (color.size() == 7 && std::sscanf(color.c_str(), "#%06x", &rgb) == 1)
      primary = ImVec4(((rgb >> 16) & 255) / 255.f, ((rgb >> 8) & 255) / 255.f,
                       (rgb & 255) / 255.f, 1);
  }
  std::optional<std::string> render(const Node &root) {
    if (root.isNull()) {
      mount.assets.clear();
      mount.state.clear();
      return std::nullopt;
    }
    auto pos = ImGui::GetCursorScreenPos(),
         avail = ImGui::GetContentRegionAvail();
    if (!mount.header.isNull()) {
      auto h = measure(mount.header, avail.x).y;
      paint(mount.header, pos, {avail.x, h});
      pos.y += h + gap;
      avail.y = std::max(1.f, avail.y - h - gap);
    }
    auto size = measure(root, avail.x);
    if (root["kind"] == "Row" || root["kind"] == "Column" ||
        root["kind"] == "List" || root["kind"] == "Card")
      size.x = avail.x;
    auto justify = str(root["props"], "justify", "start");
    if (root["kind"] == "Column" &&
        (justify != "start" ||
         std::any_of(root["children"].begin(), root["children"].end(),
                     [](const auto &child) {
                       return number(child["props"], "weight") > 0;
                     })))
      size.y = std::max(size.y, avail.y);
    paint(root, pos, size);
    // Reserve the bounds even when the last child was center/end-aligned.
    if (ImGui::GetCursorScreenPos().y < pos.y + size.y) {
      ImGui::SetCursorScreenPos({pos.x, pos.y + size.y - 1});
      ImGui::Dummy({1, 1});
    }
    prune(mount.assets, frame);
    prune(mount.state, frame);
    return action;
  }
};

// Wrap repeated mounts in independent ImGui::PushID scopes. Release the panel
// or its imgui_mounts before destroying the host graphics device.
inline std::optional<std::string> draw(Panel &panel, const std::string &surface,
                                       ImGuiTextures textures = gl_textures()) {
  ImGui::PushID(&panel);
  push_panel_id(surface);
  if (!panel.imgui_mounts)
    panel.imgui_mounts = std::make_shared<ImGuiMounts>();
  auto &views = panel.imgui_mounts->views;
  int frame = ImGui::GetFrameCount();
  for (auto it = views.begin(); it != views.end();) {
    if (it->second.seen < frame - 1)
      it = views.erase(it);
    else
      ++it;
  }
  auto &mount = views[ImGui::GetID("##mount")];
  mount.seen = frame;
  if (mount.revision != panel.revision()) {
    mount.rejected_key.clear();
    mount.tree = parse_json(panel.tree_json(surface));
    mount.theme = parse_json(panel.theme_json(surface));
    mount.header = theme_header(mount.theme);
    mount.revision = panel.revision();
  }
  ImGuiTree renderer(panel, surface, mount, textures, mount.theme);
  auto action = renderer.render(mount.tree);
  ImGui::PopID();
  ImGui::PopID();
  return action;
}
} // namespace omochi
