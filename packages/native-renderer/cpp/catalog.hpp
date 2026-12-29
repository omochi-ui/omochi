#pragma once
#include "panel.hpp"
#include <algorithm>
#include <json/json.h>
#include <memory>
#include <unordered_set>

namespace omochi {
inline Json::Value parse_json(const std::string &wire) {
  Json::CharReaderBuilder options;
  auto reader = std::unique_ptr<Json::CharReader>(options.newCharReader());
  Json::Value out;
  std::string error;
  if (!reader->parse(wire.data(), wire.data() + wire.size(), &out, &error))
    throw std::runtime_error(error);
  return out;
}

inline std::string json_wire(const Json::Value &value) {
  Json::StreamWriterBuilder options;
  options["indentation"] = "";
  return Json::writeString(options, value);
}

inline std::string str(const Json::Value &value, const char *key,
                       const char *fallback = "") {
  return value[key].isString() ? value[key].asString() : fallback;
}

// Theme nodes are synthesized by the host and have only a static key.
inline std::string view_key(const Json::Value &node) {
  return str(node, node.isMember("viewKey") ? "viewKey" : "key");
}

inline std::string visible_text(const Json::Value &node) {
  if (!node.isMember("textRuns"))
    return str(node["props"], "text");
  std::string result;
  for (const auto &run : node["textRuns"])
    result += str(run, "text");
  return result;
}
inline double number(const Json::Value &value, const char *key,
                     double fallback = 0) {
  return value[key].isNumeric() ? value[key].asDouble() : fallback;
}

inline bool flag(const Json::Value &value, const char *key) {
  return value[key].isBool() && value[key].asBool();
}

inline bool selected(const Json::Value &values, const std::string &value) {
  return std::find(values.begin(), values.end(), Json::Value(value)) !=
         values.end();
}
inline Json::Value choose(const Json::Value &props, std::string value,
                          bool multiple) {
  const auto &old = props["value"], &options = props["options"];
  Json::Value next(Json::arrayValue);
  if (multiple) {
    std::unordered_set<std::string> available;
    for (const auto &option : options)
      if (option["value"].isString())
        available.insert(option["value"].asString());
    for (const auto &item : old)
      if (item.isString() && item != value && available.erase(item.asString()))
        next.append(item);
  }
  if (!multiple || !selected(old, value))
    next.append(value);
  return next;
}

// Reuse the catalog widget paths for the optional surface identity.
inline Json::Value theme_header(const Json::Value &theme) {
  Json::Value row;
  auto add = [&](const char *key, const char *kind, const char *prop,
                 const std::string &value) -> Json::Value & {
    Json::Value child;
    child["key"] = key;
    child["id"] = key;
    child["kind"] = kind;
    child["props"][prop] = value;
    return row["children"].append(child);
  };
  auto url = str(theme, "iconUrl"), label = str(theme, "agentDisplayName");
  if (!url.empty())
    add("~theme/icon", "Image", "url", url)["props"]["variant"] = "icon";
  if (!label.empty())
    add("~theme/name", "Text", "text", label);
  if (!row.isNull()) {
    row["kind"] = "Row";
    row["key"] = "~theme";
    row["id"] = "~theme";
    row["props"]["align"] = "center";
  }
  return row;
}
inline float text_scale(const std::string &variant) {
  if (variant == "h1")
    return 2.5f;
  if (variant == "h2")
    return 2.f;
  if (variant == "h3")
    return 1.75f;
  if (variant == "h4")
    return 1.5f;
  if (variant == "h5")
    return 1.25f;
  return variant == "caption" ? .8f : 1.f;
}
} // namespace omochi
