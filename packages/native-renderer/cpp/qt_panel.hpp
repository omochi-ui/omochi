#pragma once
#include "panel.hpp"
#include <QLabel>
#include <QPushButton>
#include <QVBoxLayout>
#include <functional>

namespace omochi {
// Instantiate inside a Qt Widgets layout; call refresh() after applying server
// messages.
class QtPanel : public QWidget {
  Panel &panel;
  std::string surface;
  std::function<void(std::string)> send;
  QVBoxLayout *rows;

public:
  QtPanel(Panel &panel, std::string surface,
          std::function<void(std::string)> send, QWidget *parent = nullptr)
      : QWidget(parent), panel(panel), surface(std::move(surface)),
        send(std::move(send)), rows(new QVBoxLayout(this)) {
    refresh();
  }
  void refresh() {
    while (auto *item = rows->takeAt(0)) {
      item->widget()->hide();
      item->widget()->deleteLater();
      delete item;
    }
    for (const auto &item : panel.items(surface)) {
      auto text = QString::fromStdString(item.label);
      if (item.button) {
        // QPushButton interprets ampersands as mnemonics.
        auto *button = new QPushButton(text.replace("&", "&&"), this);
        button->setEnabled(panel.can_activate(surface, item.id));
        rows->addWidget(button);
        connect(button, &QPushButton::clicked, this, [this, id = item.id] {
          if (panel.can_activate(surface, id))
            send(panel.action(surface, id));
        });
      } else {
        auto *label = new QLabel(this);
        label->setTextFormat(Qt::PlainText);
        label->setText(text);
        rows->addWidget(label);
      }
    }
  }
};
} // namespace omochi
