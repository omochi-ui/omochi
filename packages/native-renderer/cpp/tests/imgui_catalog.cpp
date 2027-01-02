#include "catalog_fixture.hpp"
#include "imgui_panel.hpp"
#include <iostream>
#include <thread>

static bool received_image = false, received_video = false;
static ImTextureID upload(ImTextureID, const omochi::Image &image) {
  if (image.width() == 16 && image.height() == 16) {
    auto *center = image.data() + 4 * (8 * 16 + 8);
    received_image |= center[2] > 200 && center[0] < 20;
    received_video |=
        center[0] > 80 && center[1] > 80 && center[2] > 80 && center[3] == 255;
  }
  return 42;
}

int main(int argc, char **argv) {
  ImGui::CreateContext();
  try {
    auto &io = ImGui::GetIO();
    io.IniFilename = nullptr;
    io.DisplaySize = {800, 800};
    unsigned char *pixels;
    int w, h;
    io.Fonts->GetTexDataAsRGBA32(&pixels, &w, &h);
    omochi::Panel panel;
    load_catalog(panel, argv[1]);
    auto props = omochi::parse_json(
        R"({"value":["gone","hidden","hidden","old","old"],"options":[{"value":"old"},{"value":"hidden"},{"value":"new"}]})");
    require(
        omochi::choose(props, "new", true) ==
            omochi::parse_json(R"(["hidden","old","new"])"),
        "multiple selection failed to keep unique available values in order");
    require(omochi::choose(props, "old", true) ==
                omochi::parse_json(R"(["hidden"])"),
            "deselecting one item left another duplicate");
    auto calendar = [&](const char *candidate) {
      return panel.bounded_datetime(candidate, "2026-05-31", "2026-06-01");
    };
    require(calendar("2026-06-30") == "2026-06-01" &&
                calendar("2026-05-01T12:30:00") == "2026-05-31T12:30:00",
            "changing month made the adjacent day unreachable");
    auto time = [&](const char *candidate) {
      return panel.bounded_datetime(candidate, "09:45:00Z", "10:15:00Z");
    };
    require(
        time("10:45:00Z") == "10:15:00Z" && time("09:15:00Z") == "09:45:00Z" &&
            time("19:00:00.125+09:00") == "19:00:00.125+09:00",
        "hour edits must reach both limits without changing an in-range clock");
    ImVec2 pos, center;
    bool popup = false;
    int actions = 0;
    float painted_height = 0;
    auto frame = [&] {
      ImGui::NewFrame();
      ImGui::SetNextWindowPos({0, 0});
      ImGui::SetNextWindowSize(io.DisplaySize);
      ImGui::Begin("Native catalog");
      pos = ImGui::GetCursorScreenPos();
      auto &vertices = ImGui::GetWindowDrawList()->VtxBuffer;
      const int first_vertex = vertices.Size;
      if (omochi::draw(panel, "main", {upload, [](ImTextureID) {}}))
        ++actions;
      float top = FLT_MAX, bottom = -FLT_MAX;
      for (int i = first_vertex; i < vertices.Size; ++i) {
        top = std::min(top, vertices[i].pos.y);
        bottom = std::max(bottom, vertices[i].pos.y);
      }
      painted_height = bottom - top;
      auto min = ImGui::GetItemRectMin(), max = ImGui::GetItemRectMax();
      center = {(min.x + max.x) / 2, (min.y + max.y) / 2};
      popup = ImGui::IsPopupOpen(nullptr, ImGuiPopupFlags_AnyPopupId |
                                              ImGuiPopupFlags_AnyPopupLevel);
      ImGui::End();
      ImGui::Render();
    };
    auto click = [&](ImVec2 target) {
      io.AddMousePosEvent(target.x, target.y);
      frame();
      io.AddMouseButtonEvent(0, true);
      frame();
      io.AddMouseButtonEvent(0, false);
      frame();
    };
    auto root = [&](const char *definition) {
      panel.apply(
          std::string(
              R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[)") +
          definition + "]}}");
    };
    frame();
    root(R"({"id":"root","component":"Text","text":"日 月 and code"})");
    frame();
    const int plain_vertices = ImGui::GetDrawData()->TotalVtxCount;
    root(R"({"id":"root","component":"Text","text":"**日 *月*** and `code`"})");
    frame();
    const float normal_height = painted_height;
    ImGui::GetStyle().FontScaleMain = 2;
    frame();
    require(normal_height > 0 && painted_height > normal_height * 1.7f,
            "formatted text did not follow host font scaling");
    ImGui::GetStyle().FontScaleMain = 1;
    frame();
    auto styled = omochi::parse_json(panel.tree_json("main"));
    require(omochi::visible_text(styled) == "日 月 and code" &&
                ImGui::GetDrawData()->TotalVtxCount > plain_vertices,
            "ImGui did not paint the formatted runs");
    auto saved_style = ImGui::GetStyle();
    ImGui::StyleColorsLight();
    root(
        R"({"id":"root","component":"Button","variant":"primary","child":"code","action":{"event":{"name":"submit"}}},{"id":"code","component":"Text","text":"`Go`"})");
    frame();
    bool has_code_background = false;
    auto code_background = ImGui::ColorConvertFloat4ToU32({1, 1, 1, .12f});
    for (auto *list : ImGui::GetDrawData()->CmdLists)
      for (const auto &vertex : list->VtxBuffer)
        has_code_background |= vertex.col == code_background;
    require(has_code_background,
            "primary inline code lost its contrasting background");
    ImGui::GetStyle() = saved_style;
    frame();
    root(
        R"({"id":"root","component":"Tabs","tabs":[{"title":"Contacts","child":"list"},{"title":"Media","child":"media"}]})");
    frame();
    float secondTab = ImGui::CalcTextSize("Contacts").x + 12 +
                      ImGui::GetStyle().ItemSpacing.x;
    click({pos.x + secondTab + 4, pos.y + ImGui::GetFrameHeight() / 2});
    for (int i = 0; i < 150 && !received_image; ++i) {
      frame();
      std::this_thread::sleep_for(std::chrono::milliseconds(5));
    }
    require(received_image, "tab failed to display decoded SVG pixels");
    auto poster = omochi::parse_json(panel.tree_json(
        "main"))["children"][1u]["children"][0u]["props"]["url"];
    root(
        R"({"id":"root","component":"CheckBox","label":"Subscribe","value":{"@path":"/users/1/subscribed"}})");
    frame();
    click(center);
    require(omochi::parse_json(panel.tree_json("main"))["props"]["value"] ==
                true,
            "click did not edit the bound checkbox");
    if (argc > 2) {
      std::string clip =
          "data:video/"
          "x-yuv4mpeg,YUV4MPEG2%20W16%20H16%20F10:1%20Ip%20A1:1%20C420jpeg%0A";
      for (int frame = 0; frame < 8; ++frame) {
        clip += "FRAME%0A";
        for (int i = 0; i < 384; ++i)
          clip += i < 256 ? "%b4" : "%80";
      }
      Json::Value video;
      video["id"] = "root";
      video["component"] = "Video";
      video["url"] = clip;
      root(omochi::json_wire(video).c_str());
      for (int i = 0; i < 400 && !received_video; ++i) {
        frame();
        std::this_thread::sleep_for(std::chrono::milliseconds(5));
      }
      require(received_video, "video did not produce a decoded frame");
      video["posterUrl"] = poster;
      received_image = false;
      root(omochi::json_wire(video).c_str());
      for (int i = 0; i < 150 && !received_image; ++i) {
        frame();
        std::this_thread::sleep_for(std::chrono::milliseconds(5));
      }
      require(received_image, "video did not display the resolved poster");
      auto &assets = panel.imgui_mounts->views.begin()->second.assets;
      auto &asset = assets.begin()->second;
      require(omochi::omochi_player_paused(asset.player.get()),
              "video autoplayed");
      click({pos.x + 10, pos.y + 360 + ImGui::GetStyle().ItemSpacing.y + 10});
      require(!omochi::omochi_player_paused(asset.player.get()),
              "video Play control did not start playback");
      frame();
      require(assets.size() == 1 && asset.texture,
              "poster remained after playback started");
    }
    root(
        R"({"id":"root","component":"Modal","trigger":"details","content":"title"})");
    frame();
    require(!popup, "modal started open");
    click(center);
    frame();
    require(popup && actions == 0,
            "modal trigger failed to intercept the action");
    io.AddKeyEvent(ImGuiKey_Escape, true);
    frame();
    io.AddKeyEvent(ImGuiKey_Escape, false);
    frame();
    panel.apply(R"({"version":"1.0","deleteSurface":{"surfaceId":"main"}})");
    frame();
    require(panel.imgui_mounts->views.begin()->second.assets.empty(),
            "deleted surface retained media");
    load_catalog(panel, argv[1], true);
    auto &mount = panel.imgui_mounts->views.begin()->second;
    for (int i = 0; i < 150; ++i) {
      frame();
      if (mount.assets.at("~theme/icon").texture)
        break;
      std::this_thread::sleep_for(std::chrono::milliseconds(5));
    }
    require(mount.header["children"][1u]["props"]["text"] == "Contacts agent" &&
                mount.assets.at("~theme/icon").texture,
            "theme identity missing");
    panel.imgui_mounts.reset();
    ImGui::DestroyContext();
    return 0;
  } catch (const std::exception &e) {
    std::cerr << e.what() << '\n';
    ImGui::DestroyContext();
    return 1;
  }
}
