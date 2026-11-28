#pragma once
#include <cstddef>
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
void omochi_panel_free(Handle *);
bool omochi_panel_apply(Handle *, Bytes);
bool omochi_panel_can_activate(const Handle *, Bytes surface, Bytes id);
bool omochi_panel_action(Handle *, Bytes surface, Bytes id);
Bytes omochi_panel_result(const Handle *);
bool omochi_panel_row(const Handle *, Bytes surface, std::size_t index, Row *);
}

struct Item {
  bool button;
  std::string id, label;
};
class Panel {
  Handle *handle = omochi_panel_new();
  static Bytes bytes(std::string_view text) {
    return {text.data(), text.size()};
  }
  static std::string copy(Bytes text) { return {text.data, text.len}; }

public:
  Panel() = default;
  ~Panel() { omochi_panel_free(handle); }
  Panel(const Panel &) = delete;
  Panel &operator=(const Panel &) = delete;

  void apply(std::string_view json) {
    if (!omochi_panel_apply(handle, bytes(json)))
      throw std::invalid_argument(copy(omochi_panel_result(handle)));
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
};
} // namespace omochi
