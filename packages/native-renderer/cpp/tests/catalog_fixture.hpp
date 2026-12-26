#pragma once
#include "catalog.hpp"
#include <fstream>

inline void load_catalog(omochi::Panel &panel, const char *path,
                         bool identity = false) {
  std::ifstream stream(path);
  Json::Value fixture;
  if (!stream || !(stream >> fixture))
    throw std::runtime_error("Cannot read catalog fixture");
  if (identity) {
    auto &theme = fixture["initial"][0u]["createSurface"]["metadata"]
                         ["extensions"]["omochiTheme"];
    theme["agentDisplayName"] = "Contacts agent";
    theme["iconUrl"] =
        "data:image/svg+xml,%3Csvg%20xmlns=%22http://www.w3.org/2000/"
        "svg%22%20width=%2224%22%20height=%2224%22%3E%3Crect%20width=%2224%22%"
        "20height=%2224%22%20fill=%22blue%22/%3E%3C/svg%3E";
  }
  for (const auto &message : fixture["initial"])
    panel.apply(omochi::json_wire(message));
}
inline void require(bool condition, const char *message) {
  if (!condition)
    throw std::runtime_error(message);
}
