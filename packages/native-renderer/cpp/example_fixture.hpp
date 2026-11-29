#pragma once
#include "catalog.hpp"
#include "fixture.hpp"
#include <fstream>

namespace fixture {
// The examples accept --catalog or a fixture file, and an optional HTTP(S)
// base.
inline std::string load(omochi::Panel &panel, int argc, char **argv) {
  if (argc < 2) {
    for (auto *message : initial)
      panel.apply(message);
    return update;
  }
  if (argc > 2)
    panel.set_base_url(argv[2]);
  Json::Value fixture;
  if (std::string_view(argv[1]) == "--catalog")
    fixture = omochi::parse_json(catalog);
  else {
    std::ifstream input(argv[1]);
    if (!input || !(input >> fixture))
      throw std::invalid_argument("invalid fixture file");
  }
  auto &messages = fixture.isArray() ? fixture : fixture["initial"];
  if (!messages.isArray())
    throw std::invalid_argument("expected fixture message array");
  for (auto &message : messages)
    panel.apply(omochi::json_wire(message));
  return fixture.isObject() && fixture.isMember("update")
             ? omochi::json_wire(fixture["update"])
             : "";
}
} // namespace fixture
