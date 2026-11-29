#pragma once
#include "panel.hpp"
#include <QLabel>
#include <QPushButton>
#include <QVBoxLayout>
#include <functional>
#include <unordered_map>

namespace omochi {
// Instantiate inside a Qt Widgets layout; call refresh() after applying server
// messages.
class QtPanel : public QWidget {
  Panel &panel;
  std::string surface;
  std::function<void(std::string)> send;
  QVBoxLayout *rows;
  QWidget *tabAnchor;
  std::unordered_map<std::string, std::vector<QPushButton *>> buttons;

public:
  QtPanel(Panel &panel, std::string surface,
          std::function<void(std::string)> send, QWidget *parent = nullptr)
      : QWidget(parent), panel(panel), surface(std::move(surface)),
        send(std::move(send)), rows(new QVBoxLayout(this)),
        tabAnchor(new QWidget(this)) {
    // Reserve the panel's position in the window's focus chain, even when its
    // first button arrives after the host has added its other controls.
    tabAnchor->setFocusPolicy(Qt::TabFocus);
    tabAnchor->hide();
    refresh();
  }
  void refresh() {
    // Detach the layout items while keeping buttons alive for keyboard focus
    // and in-progress presses. A component can appear more than once.
    while (rows->count()) {
      auto *item = rows->takeAt(rows->count() - 1);
      if (auto *label = qobject_cast<QLabel *>(item->widget())) {
        label->hide();
        label->deleteLater();
      }
      delete item;
    }
    std::unordered_map<std::string, std::size_t> occurrences;
    QWidget *previous = tabAnchor;
    for (const auto &item : panel.items(surface)) {
      auto text = QString::fromStdString(item.label);
      if (item.button) {
        auto &instances = buttons[item.id];
        auto occurrence = occurrences[item.id]++;
        if (occurrence == instances.size()) {
          auto *button = new QPushButton(this);
          connect(button, &QPushButton::clicked, this, [this, id = item.id] {
            if (panel.can_activate(surface, id))
              send(panel.action(surface, id));
          });
          instances.push_back(button);
        }
        auto *button = instances[occurrence];
        // QPushButton interprets ampersands as mnemonics.
        button->setText(text.replace("&", "&&"));
        button->setEnabled(panel.can_activate(surface, item.id));
        rows->addWidget(button);
        setTabOrder(previous, button);
        previous = button;
      } else {
        auto *label = new QLabel(this);
        label->setTextFormat(Qt::PlainText);
        label->setText(text);
        rows->addWidget(label);
      }
    }
    for (auto it = buttons.begin(); it != buttons.end();) {
      auto &instances = it->second;
      auto count = occurrences[it->first];
      while (instances.size() > count) {
        auto *button = instances.back();
        button->hide();
        button->deleteLater();
        instances.pop_back();
      }
      if (instances.empty())
        it = buttons.erase(it);
      else
        ++it;
    }
  }
};
} // namespace omochi
