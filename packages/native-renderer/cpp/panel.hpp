#pragma once
#include <cstddef>
#include <memory>
#include <optional>
#include <stdexcept>
#include <string>
#include <string_view>
#include <vector>

namespace omochi {
// The handle owns both the validated surface and its last result. Returned
// slices borrow from it until the next mutation. Panel copies slices before
// calling back into the host.
extern "C" {
struct Handle;
struct Bytes {
  const char *data;
  std::size_t len;
};
struct Row {
  Bytes id, label;
  bool button;
};
Handle *omochi_panel_new();
bool omochi_panel_base_url(Handle *, Bytes);
bool omochi_panel_capabilities(Handle *);
bool omochi_panel_locale(Handle *, Bytes);
void omochi_panel_free(Handle *);
bool omochi_panel_apply(Handle *, Bytes);
bool omochi_panel_can_activate(const Handle *, Bytes surface, Bytes id);
bool omochi_panel_action(Handle *, Bytes surface, Bytes id);
bool omochi_panel_tree(Handle *, Bytes surface);
bool omochi_panel_theme(Handle *, Bytes surface);
bool omochi_panel_bounded_datetime(Handle *, Bytes value, Bytes min, Bytes max);
bool omochi_panel_edit(Handle *, Bytes surface, Bytes key, Bytes json);
bool omochi_panel_edit_instance(Handle *, Bytes surface, Bytes key, Bytes json);
bool omochi_panel_activate(Handle *, Bytes surface, Bytes key);
bool omochi_panel_activate_instance(Handle *, Bytes surface, Bytes key);
Bytes omochi_panel_result(const Handle *);
bool omochi_panel_row(const Handle *, Bytes surface, std::size_t index, Row *);
}

struct Item {
  bool button;
  std::string id, label;
};
class Panel {
  Handle *handle = omochi_panel_new();
  std::size_t revision_ = 0;
  static Bytes bytes(std::string_view text) {
    return {text.data(), text.size()};
  }
  static std::string copy(Bytes text) { return {text.data, text.len}; }

public:
  // The immediate-mode view retains decoded assets and widget state per host
  // mount.
  std::shared_ptr<class ImGuiMounts> imgui_mounts;
  std::size_t revision() const { return revision_; }
  void set_base_url(std::string_view url) {
    if (!omochi_panel_base_url(handle, bytes(url)))
      throw std::invalid_argument(copy(omochi_panel_result(handle)));
    ++revision_;
  }
  void set_locale(std::string_view locale) {
    if (!omochi_panel_locale(handle, bytes(locale)))
      throw std::invalid_argument(copy(omochi_panel_result(handle)));
    ++revision_;
  }
  std::string capabilities() {
    omochi_panel_capabilities(handle);
    return copy(omochi_panel_result(handle));
  }
  Panel() = default;
  ~Panel() { omochi_panel_free(handle); }
  Panel(const Panel &) = delete;
  Panel &operator=(const Panel &) = delete;

  void apply(std::string_view json) {
    if (!omochi_panel_apply(handle, bytes(json)))
      throw std::invalid_argument(copy(omochi_panel_result(handle)));
    ++revision_;
  }
  std::string tree_json(std::string_view surface) {
    if (!omochi_panel_tree(handle, bytes(surface)))
      throw std::invalid_argument(copy(omochi_panel_result(handle)));
    return copy(omochi_panel_result(handle));
  }
  std::string theme_json(std::string_view surface) {
    if (!omochi_panel_theme(handle, bytes(surface)))
      throw std::invalid_argument(copy(omochi_panel_result(handle)));
    return copy(omochi_panel_result(handle));
  }
  std::string bounded_datetime(std::string_view value, std::string_view min,
                               std::string_view max) {
    if (!omochi_panel_bounded_datetime(handle, bytes(value), bytes(min),
                                       bytes(max)))
      throw std::invalid_argument(copy(omochi_panel_result(handle)));
    return copy(omochi_panel_result(handle));
  }
  // Read immediately after a failed edit, before a tree refresh.
  std::string edit_error() const { return copy(omochi_panel_result(handle)); }
  bool edit(std::string_view surface, std::string_view key,
            std::string_view value) {
    return edit_with(omochi_panel_edit, surface, key, value);
  }
  bool edit_instance(std::string_view surface, std::string_view key,
                     std::string_view value) {
    return edit_with(omochi_panel_edit_instance, surface, key, value);
  }
  // A successful instance edit returns only the continuing editor's key.
  bool edit_and_rebind(std::string_view surface, std::string &key,
                       std::string_view value) {
    if (!edit_instance(surface, key, value))
      return false;
    key = copy(omochi_panel_result(handle));
    return true;
  }
  std::optional<std::string> activate(std::string_view surface,
                                      std::string_view key) {
    return activate_with(omochi_panel_activate, surface, key);
  }
  std::optional<std::string> activate_instance(std::string_view surface,
                                               std::string_view key) {
    return activate_with(omochi_panel_activate_instance, surface, key);
  }
  bool can_activate(std::string_view surface, std::string_view id) const {
    return omochi_panel_can_activate(handle, bytes(surface), bytes(id));
  }
  std::string action(std::string_view surface, std::string_view id) {
    if (!omochi_panel_action(handle, bytes(surface), bytes(id)))
      throw std::invalid_argument(copy(omochi_panel_result(handle)));
    return copy(omochi_panel_result(handle));
  }
  std::vector<Item> items(std::string_view surface) const {
    std::vector<Item> items;
    Row row{};
    for (std::size_t i = 0; omochi_panel_row(handle, bytes(surface), i, &row);
         ++i)
      items.push_back({row.button, copy(row.id), copy(row.label)});
    return items;
  }

private:
  bool edit_with(decltype(&omochi_panel_edit) apply, std::string_view surface,
                 std::string_view key, std::string_view value) {
    if (!apply(handle, bytes(surface), bytes(key), bytes(value)))
      return false;
    ++revision_;
    return true;
  }
  std::optional<std::string>
  activate_with(decltype(&omochi_panel_activate) apply,
                std::string_view surface, std::string_view key) {
    if (!apply(handle, bytes(surface), bytes(key)))
      return std::nullopt;
    auto message = copy(omochi_panel_result(handle));
    if (message.empty())
      return std::nullopt;
    return message;
  }
};
} // namespace omochi
