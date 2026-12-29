#include "imgui_panel.hpp"
#include "fixture.hpp"
#include <array>
#include <cstdio>

// Render one A2UI button at a time, recording the actual ID from ImGui.
static ImGuiID button_id(omochi::Panel &panel, std::string surface,
                         std::string id) {
  panel.apply(
      R"({"version":"1.0","updateComponents":{"surfaceId":")" + surface +
      R"(","components":[{"id":"root","component":"Column","children":[")" +
      id + R"("]},{"id":")" + id +
      R"(","component":"Button","child":"label","action":{"event":{"name":"run"}}},{"id":"label","component":"Text","text":"Run"}]}})");
  omochi::draw(panel, surface);
  return ImGui::GetItemID();
}

static bool keyboard_edits_follow_limits() {
  omochi::Panel panel;
  panel.apply(
      R"({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json","components":[{"id":"root","component":"Slider","max":0.0004,"value":0,"steps":4}]}})");
  auto &io = ImGui::GetIO();
  io.ConfigFlags |= ImGuiConfigFlags_NavEnableKeyboard;
  auto value = [&] {
    return omochi::parse_json(panel.tree_json("main"))["props"]["value"]
        .asDouble();
  };
  ImVec2 center;
  auto frame = [&] {
    ImGui::NewFrame();
    ImGui::SetNextWindowPos({0, 0});
    ImGui::SetNextWindowSize(io.DisplaySize);
    ImGui::Begin("Slider steps");
    omochi::draw(panel, "main");
    const auto min = ImGui::GetItemRectMin();
    const auto max = ImGui::GetItemRectMax();
    center = {(min.x + max.x) / 2, (min.y + max.y) / 2};
    ImGui::End();
    ImGui::Render();
  };
  auto click_last = [&] {
    frame();
    io.AddMousePosEvent(center.x, center.y);
    frame();
    io.AddMouseButtonEvent(0, true);
    frame();
    io.AddMouseButtonEvent(0, false);
    frame();
  };
  click_last();
  if (value() != 0.0002)
    return false;

  // Clicking the slider above gave it keyboard focus. Space activates it
  // without switching to the text editor used for direct numeric entry.
  ImGui::SetNavCursorVisible(true);
  auto keypress = [&](ImGuiKey key) {
    io.AddKeyEvent(key, true);
    frame();
    io.AddKeyEvent(key, false);
    frame();
  };
  auto press = [&](ImGuiKey key) {
    keypress(key);
    return value();
  };
  panel.apply(
      R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Slider","max":100,"value":0,"steps":4}]}})");
  frame();
  if (press(ImGuiKey_Space) != 0 || press(ImGuiKey_RightArrow) != 25 ||
      press(ImGuiKey_RightArrow) != 50 || press(ImGuiKey_LeftArrow) != 25) {
    std::fprintf(stderr, "Unexpected keyboard slider value: %g\n", value());
    return false;
  }
  // With more than 100 intervals, a 1% nudge would skip ticks instead.
  panel.apply(
      R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Slider","max":100,"value":0,"steps":200}]}})");
  frame();
  if (press(ImGuiKey_RightArrow) != 0.5)
    return false;
  panel.apply(
      R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Slider","max":100,"value":0}]}})");
  frame();
  if (press(ImGuiKey_RightArrow) != 1)
    return false;
  panel.apply(R"({"version":"1.0","updateComponents":{"surfaceId":"main",
    "components":[{"id":"root","component":"DateTimeInput","enableDate":true,
        "enableTime":true,"value":"2026-12-21T14:20:35Z","max":"15:30:00Z"}]}})");
  auto increment_last = [&] {
    click_last();
    ImGui::SetNavCursorVisible(true);
    keypress(ImGuiKey_Space);
    keypress(ImGuiKey_RightArrow);
    return omochi::parse_json(panel.tree_json("main"))["props"]["value"];
  };
  if (increment_last() != "2026-12-21T14:20:36Z")
    return false;
  panel.apply(R"({"version":"1.0","updateComponents":{"surfaceId":"main",
    "components":[{"id":"root","component":"DateTimeInput","enableDate":true,
        "value":"","min":"2026-05-01","max":"2026-05-31"}]}})");
  frame();
  return omochi::parse_json(panel.tree_json("main"))["props"]["value"] == "" &&
         increment_last() == "2026-05-02";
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

static bool decoder_skips_removed_assets_and_retries_after_saturation() {
  auto &decoder = omochi::ImageDecoder::instance();
  std::promise<void> running, resume;
  std::shared_ptr<omochi::ImageDecoder::Task> active;
  auto worker = decoder.decode(active, [&](const omochi::MediaRequest *) {
    running.set_value();
    resume.get_future().wait();
    return std::shared_ptr<omochi::Image>{};
  });
  running.get_future().wait();
  int obsolete = 0;
  auto job = [&](const omochi::MediaRequest *) {
    ++obsolete;
    return std::shared_ptr<omochi::Image>{};
  };
  std::shared_ptr<omochi::ImageDecoder::Task> discarded, retained;
  for (int i = 0; i < 7; ++i) {
    decoder.decode(discarded, job);
    discarded.reset();
  }
  auto last = decoder.decode(retained, job);
  bool full = !decoder.decode(discarded, job).valid();
  resume.set_value();
  worker.get();
  last.get();
  auto retry = decoder.decode(discarded, job);
  retry.get();
  return full && obsolete == 2;
}

int main(int argc, char **argv) {
  if (argc == 2) {
    std::string url = argv[1];
    std::shared_ptr<omochi::ImageDecoder::Task> active;
    auto decoded = omochi::ImageDecoder::instance().decode(
        active, [url](const omochi::MediaRequest *request) {
          return omochi::load_image(request, url);
        });
    // The test server signals after accepting the request. Returning exercises
    // the normal static decoder destructor while the response is outstanding.
    return std::getchar() == '\n' ? 0 : 1;
  }
  if (!decoder_skips_removed_assets_and_retries_after_saturation())
    return 1;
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
        R"({"version":"1.0","createSurface":{"surfaceId":")" + surface +
        R"(","catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"}})");
  // Surface IDs can contain ImGui hash delimiters. Component IDs must be
  // identifiers in A2UI 1.0.
  auto first = button_id(panel, "a###main", "approveDecision");
  auto second = button_id(panel, "a###main", "rejectDecision");
  auto third = button_id(panel, "b###main", "approveDecision");
  ImGui::End();
  ImGui::Render();
  const bool routed = clicks_reach_their_mount();
  const bool stepped = keyboard_edits_follow_limits();
  ImGui::DestroyContext();
  return first != 0 && first != second && first != third && routed && stepped
             ? 0
             : 1;
}
