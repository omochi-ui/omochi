#pragma once
#include "qt_media.hpp"
#include <QAccessibleWidget>
#include <QApplication>
#include <QCalendarWidget>
#include <QCheckBox>
#include <QDateTimeEdit>
#include <QDialog>
#include <QDialogButtonBox>
#include <QDoubleValidator>
#include <QKeyEvent>
#include <QLineEdit>
#include <QListWidget>
#include <QPlainTextEdit>
#include <QPointer>
#include <QScopedValueRollback>
#include <QScrollArea>
#include <QSignalBlocker>
#include <QTabWidget>
#include <QTimeZone>
#include <QTimer>
#include <cmath>
#include <functional>
#include <limits>
#include <map>
#include <memory>
#include <set>

namespace omochi {
inline QString qtext(const Json::Value &props, const char *key,
                     const char *fallback = "") {
  return QString::fromStdString(str(props, key, fallback));
}
inline QString styled_html(const Json::Value &node) {
  QString html;
  bool styled = false;
  for (const auto &run : node["textRuns"]) {
    QString part = qtext(run, "text").toHtmlEscaped();
    for (auto [field, tag] : {std::pair{"bold", "b"},
                              {"italic", "i"},
                              {"strike", "s"},
                              {"code", "code"}}) {
      if (flag(run, field)) {
        part = QString("<%1>%2</%1>").arg(tag, part);
        styled = true;
      }
    }
    html += part;
  }
  return styled ? "<span style='white-space:pre-wrap'>" + html + "</span>"
                : QString();
}
inline void empty_layout(QLayout *layout) {
  // Detach layout items only. Retained controls keep their native identity,
  // keyboard focus, pointer grabs and in-flight editor composition.
  while (auto *item = layout->takeAt(0))
    delete item;
}

class QtPanel : public QWidget {
  // A step can cross a daily bound before the next section can be edited.
  // Keep explicit out-of-range input on the normal validation path.
  class ClockEdit final : public QDateTimeEdit {
    bool stepping = false, dateEnabled = false, timeEnabled = false;
    std::string minimum, maximum;
    QString suffix;
    QDateTime committed;
    bool clamped = false;

    // Selecting the date already on screen need not emit dateTimeChanged.
    // A refresh or focus loss alone must never confirm the projected date.
    void confirm(QDate day) {
      if (clamped && day == date() && !signalsBlocked())
        submit(dateTime());
    }
    void keyPressEvent(QKeyEvent *event) override {
      QDateTimeEdit::keyPressEvent(event);
      if (event->key() == Qt::Key_Return || event->key() == Qt::Key_Enter)
        confirm(date());
    }

    // Use a fixed calendar so local DST cannot shift the projected fields.
    QDateTime editorValue(QString wall) const {
      if (timeEnabled && !dateEnabled)
        wall.prepend("2000-01-01T");
      else if (dateEnabled && !timeEnabled)
        wall += "T00:00:00";
      return QDateTime::fromString(wall + "Z", Qt::ISODate);
    }

  public:
    using QDateTimeEdit::QDateTimeEdit;
    std::function<void(QDateTime)> submit;
    void stepBy(int steps) override {
      QScopedValueRollback<bool> guard(stepping, true);
      QDateTimeEdit::stepBy(steps);
    }
    QString configure(const Json::Value &p, const Json::Value &clock) {
      dateEnabled = flag(p, "enableDate");
      timeEnabled = flag(p, "enableTime");
      auto format = dateEnabled && timeEnabled ? "yyyy-MM-dd HH:mm:ss"
                    : timeEnabled              ? "HH:mm:ss"
                                               : "yyyy-MM-dd";
      setVisible(dateEnabled || timeEnabled);
      if (displayFormat() != format)
        setDisplayFormat(format);
      minimum = str(p, "min");
      maximum = str(p, "max");
      setCalendarPopup(dateEnabled);

      clearMinimumDateTime();
      clearMaximumDateTime();
      setTimeRange(QTime(0, 0), QTime(23, 59, 59, 999));
      suffix = qtext(clock, "suffix");
      const auto lo = qtext(clock, "min"), hi = qtext(clock, "max");
      // Qt disables stepping before stepBy if an intermediate clock
      // (09:45 -> 10:45) would cross the limit (10:15). Constrain only
      // calendar days here. Core checks the full clock for every edit.
      auto day = [](const QString &value) {
        return QDate::fromString(value.section('T', 0, 0), Qt::ISODate);
      };
      if (const auto min = day(lo); min.isValid())
        setMinimumDate(min);
      if (const auto max = day(hi); max.isValid())
        setMaximumDate(max);
      const auto selected = editorValue(qtext(clock, "value"));
      setSpecialValueText(selected.isValid() ? QString() : " ");
      setDateTime(selected.isValid() ? selected : minimumDateTime());
      committed = dateTime();
      clamped = dateEnabled && selected.isValid() && selected.date() != date();
      if (!clamped)
        return {};
      auto *calendar = calendarWidget();
      connect(calendar, &QCalendarWidget::clicked, this, &ClockEdit::confirm,
              Qt::UniqueConnection);
      connect(calendar, &QCalendarWidget::activated, this, &ClockEdit::confirm,
              Qt::UniqueConnection);
      return tr("%1 is outside the allowed range. Select a date or press Enter "
                "to confirm %2.")
          .arg(selected.date().toString(Qt::ISODate),
               date().toString(Qt::ISODate));
    }
    std::string candidate(Panel &panel, const QDateTime &dt) const {
      auto value = dateEnabled && timeEnabled
                       ? dt.toString("yyyy-MM-dd'T'HH:mm:ss")
                   : dateEnabled ? dt.date().toString(Qt::ISODate)
                                 : dt.time().toString(Qt::ISODate);
      if (timeEnabled)
        value += suffix;
      if (timeEnabled && stepping)
        return panel.bounded_datetime(value.toStdString(), minimum, maximum);
      return value.toStdString();
    }

    void accept(const QDateTime &dt, const std::string &next) {
      clamped = false;
      committed = dt;
      if (timeEnabled && stepping) {
        // Use the bounded wall clock without converting its zone.
        const auto bounded = QString::fromStdString(next);
        const int width = dateEnabled ? 19 : 8;
        committed = editorValue(bounded.left(width));
        const QSignalBlocker blocker(this);
        setDateTime(committed);
        suffix = bounded.mid(width);
      }
      setProperty("a2uiEditError", {});
    }

    void reject(const std::string &error) {
      setProperty("a2uiEditError", QString::fromStdString(error));
      const QSignalBlocker blocker(this);
      setDateTime(committed);
    }
  };

  // Hide the whole accessible subtree without changing painting, focus,
  // or the widget-specific interfaces of visible controls.
  class AccessibleGroup final : public QAccessibleWidget {
    bool hidden() const {
      return widget()->property("accessibilityHidden").toBool();
    }

  public:
    explicit AccessibleGroup(QWidget *widget) : QAccessibleWidget(widget) {}
    QAccessible::State state() const override {
      auto result = QAccessibleWidget::state();
      if (hidden())
        result.invisible = true;
      return result;
    }
    int childCount() const override {
      return hidden() ? 0 : QAccessibleWidget::childCount();
    }
    QAccessibleInterface *child(int index) const override {
      return hidden() ? nullptr : QAccessibleWidget::child(index);
    }
    int indexOfChild(const QAccessibleInterface *item) const override {
      return hidden() ? -1 : QAccessibleWidget::indexOfChild(item);
    }
    QAccessibleInterface *focusChild() const override {
      return hidden() ? nullptr : QAccessibleWidget::focusChild();
    }
    QAccessibleInterface *childAt(int x, int y) const override {
      return hidden() ? nullptr : QAccessibleWidget::childAt(x, y);
    }
  };

  struct Slot {
    QPointer<QWidget> wrapper, control;
    // A recycled editor dispatches through its current callback. A widget
    // awaiting deleteLater keeps its own expired key.
    std::shared_ptr<std::string> callback_key = std::make_shared<std::string>();
    QLabel *label{}, *error{};
    QBoxLayout *body{};
    QDialog *dialog{};
    QLineEdit *filter{};
    QString type;
    QString announcement;
  };
  Panel &panel;
  std::string surface;
  std::function<void(std::string)> send;
  QVBoxLayout *rows;
  QWidget *tabAnchor;
  std::map<std::string, Slot> slots_;
  std::set<std::string> live;
  std::vector<QWidget *> order;
  bool pending = false;

  void focusable(QWidget *widget) {
    if (widget && (widget->focusPolicy() & Qt::TabFocus))
      order.push_back(widget);
  }
  bool edit(std::string &key, const Json::Value &value) {
    const bool accepted = panel.edit_and_rebind(surface, key, json_wire(value));
    schedule_refresh();
    return accepted;
  }
  void schedule_refresh() {
    if (pending)
      return;
    pending = true;
    QTimer::singleShot(0, this, [this] {
      pending = false;
      refresh();
    });
  }
  static void rich_button(QPushButton *button, QWidget *content,
                          const Json::Value &p, const QColor &primary) {
    const auto variant = str(p, "variant");
    button->setFlat(variant == "borderless");
    QString content_style;
    if (variant == "primary") {
      const auto color = primary.isValid()
                             ? primary
                             : button->palette().color(QPalette::Highlight);
      const auto fg = color.lightnessF() > .55 ? "black" : "white";
      content_style = QString("QLabel { color: %1; }").arg(fg);
      button->setStyleSheet(QString("QPushButton "
                                    "{background-color:%1;color:%2;border-"
                                    "radius:4px;padding:4px 9px;}")
                                .arg(color.name(), fg));
    } else
      button->setStyleSheet({});
    if (content)
      content->setStyleSheet(content_style);
  }
  QColor primary;
  QWidget *render(const Json::Value &node, QWidget *parent) {
    if (node.isNull() || node["kind"] == "Missing")
      return nullptr;
    const auto kind = str(node, "kind"), key = view_key(node);
    const auto &p = node["props"], &children = node["children"];
    auto &slot = slots_[key];
    QString type = QString::fromStdString(kind);
    if (kind == "TextField" && p["variant"] == "longText")
      type += "/long";
    if (slot.wrapper && type != slot.type) {
      slot.wrapper->hide();
      slot.wrapper->deleteLater();
      slot = {};
    }
    *slot.callback_key = str(node, "key");
    live.insert(key);
    const bool fresh = !slot.wrapper;
    if (fresh) {
      slot.type = type;
      slot.wrapper = new QWidget(parent);
      QAccessible::registerAccessibleInterface(
          new AccessibleGroup(slot.wrapper));
      slot.wrapper->setObjectName(QString::fromStdString(key));
      slot.wrapper->setProperty("componentId", qtext(node, "id"));
      auto *outer = new QVBoxLayout(slot.wrapper);
      bool structural = kind == "Row" || kind == "Column" || kind == "List";
      auto margin = structural ? 0 : 6;
      outer->setContentsMargins(margin, margin, margin, margin);
      outer->setSpacing(2);
      slot.label = new QLabel(slot.wrapper);
      slot.label->setTextFormat(Qt::PlainText);
      outer->addWidget(slot.label);
      slot.control = make_control(slot, kind);
      outer->addWidget(slot.control);
      slot.error = new QLabel(slot.wrapper);
      slot.error->setTextFormat(Qt::PlainText);
      slot.error->setWordWrap(true);
      outer->addWidget(slot.error);
    }
    if (slot.wrapper->parentWidget() != parent)
      slot.wrapper->setParent(parent);
    const auto &a11y = p["accessibility"];
    // The modal uses this same control for its trigger.
    const bool hidden =
        flag(a11y, "hidden") ||
        (kind == "Modal" &&
         flag(children[0u]["props"]["accessibility"], "hidden"));
    if (hidden != slot.wrapper->property("accessibilityHidden").toBool()) {
      slot.wrapper->setProperty("accessibilityHidden", hidden);
      QAccessibleEvent event(slot.wrapper, hidden ? QAccessible::ObjectHide
                                                  : QAccessible::ObjectShow);
      QAccessible::updateAccessibility(&event);
    }
    auto *control = slot.control.data();
    const auto label = qtext(p, "label");
    bool show_label = !label.isEmpty() && kind != "CheckBox";
    slot.label->setVisible(show_label);
    if (show_label) {
      slot.label->setText(label);
      slot.label->setBuddy(control);
    }
    const QSignalBlocker blocker(control);
    QStringList errors;
    if (kind == "DateTimeInput") {
      auto *date = static_cast<ClockEdit *>(control);
      if (auto notice = date->configure(p, node["clock"]); !notice.isEmpty())
        errors << notice;
    }
    if (auto error = control->property("a2uiEditError"); error.isValid()) {
      errors << error.toString();
      control->setProperty("a2uiEditError", {});
    }
    for (const auto &msg : node["errors"])
      if (msg.isString())
        errors << QString::fromStdString(msg.asString());
    for (const auto &notice : node["notices"])
      errors << qtext(notice, "message");
    slot.error->setText(errors.join('\n'));
    slot.error->setVisible(!errors.empty());
    control->setAccessibleName(
        qtext(a11y, "label").isEmpty() ? label : qtext(a11y, "label"));
    auto description = qtext(a11y, "description");
    if (description.isEmpty())
      description = qtext(p, "description");
    control->setAccessibleDescription(
        description + (errors.empty() ? QString() : " " + errors.join(' ')));
    if (kind == "TextField" || kind == "Slider" || kind == "ChoicePicker" ||
        kind == "CheckBox" || kind == "DateTimeInput")
      control->setEnabled(flag(node, "enabled"));
    if (kind == "Text") {
      auto *text = static_cast<QLabel *>(control);
      const auto html = styled_html(node);
      text->setTextFormat(html.isEmpty() ? Qt::PlainText : Qt::RichText);
      text->setText(html.isEmpty() ? QString::fromStdString(visible_text(node))
                                   : html);
      auto f = font();
      auto variant = str(p, "variant");
      f.setPointSizeF(f.pointSizeF() * text_scale(variant));
      f.setBold(variant.size() == 2 && variant[0] == 'h');
      f.setItalic(variant == "caption");
      text->setFont(f);
    } else if (kind == "Icon" || kind == "Image") {
      static_cast<QtImage *>(control)->configure(p, kind == "Icon");
    } else if (kind == "AudioPlayer" || kind == "Video") {
      static_cast<QtPlayer *>(control)->configure(p);
    } else if (kind == "Row" || kind == "Column" || kind == "Card" ||
               kind == "List") {
      const bool horizontal =
          kind == "Row" || (kind == "List" && p["direction"] == "horizontal");
      slot.body->setDirection(horizontal ? QBoxLayout::LeftToRight
                                         : QBoxLayout::TopToBottom);
      arrange(slot.body, children, p, horizontal);
    } else if (kind == "Button" || kind == "Modal") {
      auto *button = static_cast<QPushButton *>(control);
      const auto &trigger = children[0u];
      if (kind == "Modal" && !hidden && button->accessibleName().isEmpty())
        button->setAccessibleName(
            qtext(trigger["props"]["accessibility"], "label"));
      const auto &child = kind == "Modal" && trigger["kind"] == "Button"
                              ? trigger["children"][0u]
                              : trigger;
      // Qt falls back to QPushButton::text() when its accessible name
      // is empty. Keep hidden captions in their own visual-only subtree.
      const bool hiddenCaption =
          flag(child["props"]["accessibility"], "hidden");
      const bool plain =
          child.isNull() || (child["kind"] == "Text" && !hiddenCaption &&
                             styled_html(child).isEmpty());
      QString text =
          plain ? QString::fromStdString(visible_text(child)) : QString();
      button->setText(text.replace("&", "&&"));
      if (!hiddenCaption && button->accessibleName().isEmpty())
        button->setAccessibleName(QString::fromStdString(visible_text(child)));
      empty_layout(slot.body);
      QWidget *content = nullptr;
      if (!plain) {
        content = render(child, button);
        if (content) {
          content->setAttribute(Qt::WA_TransparentForMouseEvents);
          for (auto *sub : content->findChildren<QWidget *>())
            sub->setFocusPolicy(Qt::NoFocus);
          slot.body->addWidget(content);
          content->show();
          button->setMinimumSize(slot.body->sizeHint());
        }
      } else
        button->setMinimumSize(0, 0);
      rich_button(button, content, kind == "Modal" ? trigger["props"] : p,
                  primary);
      button->setEnabled(trigger["kind"] != "Missing" &&
                         (kind == "Modal" || flag(node, "enabled")));
      focusable(button);
      if (kind == "Modal" && slot.dialog->isVisible()) {
        auto *layout = static_cast<QVBoxLayout *>(slot.dialog->layout());
        if (auto *body = render(children[1u], slot.dialog)) {
          layout->insertWidget(0, body);
          body->show();
        }
      }
    } else if (kind == "Tabs") {
      auto *tabs = static_cast<QTabWidget *>(control);
      while (tabs->count() > int(children.size())) {
        auto *page = tabs->widget(tabs->count() - 1);
        tabs->removeTab(tabs->count() - 1);
        page->deleteLater();
      }
      for (Json::ArrayIndex i = 0; i < children.size(); i++) {
        // Keep the tab page even when its referenced definition has not arrived
        // yet.
        QWidget *page =
            i < unsigned(tabs->count()) ? tabs->widget(int(i)) : nullptr;
        if (!page) {
          page = new QWidget(tabs);
          auto *l = new QVBoxLayout(page);
          l->setContentsMargins(0, 0, 0, 0);
          tabs->addTab(page, {});
        }
        auto *l = static_cast<QVBoxLayout *>(page->layout());
        empty_layout(l);
        if (int(i) == tabs->currentIndex())
          if (auto *child = render(children[i], page)) {
            l->addWidget(child);
            child->show();
          }
        tabs->setTabText(int(i),
                         qtext(p["tabs"][i], "title").replace("&", "&&"));
      }
    } else if (kind == "Divider") {
      auto *line = static_cast<QFrame *>(control);
      line->setFrameShape(p["axis"] == "vertical" ? QFrame::VLine
                                                  : QFrame::HLine);
      line->setMinimumHeight(p["axis"] == "vertical" ? 16 : 1);
    } else if (kind == "TextField") {
      if (auto *field = qobject_cast<QLineEdit *>(control)) {
        auto variant = str(p, "variant");
        field->setPlaceholderText(qtext(p, "placeholder"));
        field->setEchoMode(variant == "obscured" ? QLineEdit::Password
                                                 : QLineEdit::Normal);
        field->setInputMethodHints(
            variant == "number" ? Qt::ImhFormattedNumbersOnly : Qt::ImhNone);
        field->setValidator(variant == "number"
                                ? field->findChild<QDoubleValidator *>()
                                : nullptr);
        if (field->text() != qtext(p, "value"))
          field->setText(qtext(p, "value"));
      } else {
        auto *multiline = static_cast<QPlainTextEdit *>(control);
        multiline->setPlaceholderText(qtext(p, "placeholder"));
        if (multiline->toPlainText() != qtext(p, "value"))
          multiline->setPlainText(qtext(p, "value"));
      }
      focusable(control);
    } else if (kind == "CheckBox") {
      auto *check = static_cast<QCheckBox *>(control);
      check->setText(QString(label).replace("&", "&&"));
      check->setChecked(flag(p, "value"));
      focusable(check);
    } else if (kind == "Slider") {
      auto *slider = static_cast<QSlider *>(control);
      double lo = number(p, "min"), hi = number(p, "max", 1);
      slider->setProperty("minimumValue", lo);
      slider->setProperty("maximumValue", hi);
      slider->setRange(0, static_cast<int>(std::min(
                              number(p, "steps", 10000),
                              double(std::numeric_limits<int>::max()))));
      double position = 0;
      if (hi > lo) {
        const double value = std::clamp(number(p, "value"), lo, hi);
        const double scale = std::isfinite(hi - lo) ? 1. : .5;
        position = (value * scale - lo * scale) / (hi * scale - lo * scale);
      }
      slider->setValue(int(std::round(slider->maximum() * position)));
      focusable(slider);
    } else if (kind == "ChoicePicker") {
      configure_choices(slot, p);
    } else if (kind == "DateTimeInput") {
      focusable(control);
    }
#if QT_VERSION >= QT_VERSION_CHECK(6, 8, 0)
    // Announce changed content once. Never include editable text, which
    // can contain obscured input.
    QStringList parts{control->accessibleName(),
                      QString::fromStdString(visible_text(node)),
                      control->accessibleDescription()};
    parts.removeAll(QString());
    parts.removeDuplicates();
    const auto announcement = parts.join(' ');
    const auto mode = str(a11y, "live");
    if (!fresh && !hidden && !announcement.isEmpty() &&
        announcement != slot.announcement &&
        (mode == "polite" || mode == "assertive")) {
      QAccessibleAnnouncementEvent event(control, announcement);
      if (mode == "assertive")
        event.setPoliteness(QAccessible::AnnouncementPoliteness::Assertive);
      QAccessible::updateAccessibility(&event);
    }
    slot.announcement = announcement;
#endif
    return slot.wrapper;
  }

  void arrange(QBoxLayout *layout, const Json::Value &children,
               const Json::Value &p, bool horizontal) {
    empty_layout(layout);
    auto justify = str(p, "justify", "start"),
         align = str(p, "align", "stretch");
    bool weighted = std::any_of(children.begin(), children.end(), [](auto &c) {
      return number(c["props"], "weight") > 0;
    });
    auto cross = horizontal ? (align == "start" ? Qt::AlignTop
                               : align == "end" ? Qt::AlignBottom
                                                : Qt::AlignVCenter)
                            : (align == "start" ? Qt::AlignLeft
                               : align == "end" ? Qt::AlignRight
                                                : Qt::AlignHCenter);
    if (!weighted && (justify == "end" || justify == "center" ||
                      justify == "spaceAround" || justify == "spaceEvenly"))
      layout->addStretch(1);
    bool first = true;
    for (const auto &child : children) {
      auto *widget = render(child, layout->parentWidget());
      if (!widget)
        continue;
      if (!weighted && !first &&
          (justify == "spaceBetween" || justify == "spaceAround" ||
           justify == "spaceEvenly"))
        layout->addStretch(justify == "spaceAround" ? 2 : 1);
      const double weight = number(child["props"], "weight");
      int stretch = weight > 0 ? int(std::clamp(weight * 100., 1., 100000.))
                               : (justify == "stretch" ? 1 : 0);
      layout->addWidget(widget, stretch,
                        align == "stretch" ? Qt::Alignment{}
                                           : Qt::Alignment(cross));
      widget->show();
      first = false;
    }
    if (!weighted && (justify == "start" || justify == "center" ||
                      justify == "spaceAround" || justify == "spaceEvenly"))
      layout->addStretch(1);
  }

  QWidget *make_control(Slot &slot, const std::string &kind) {
    auto key = slot.callback_key;
    auto *parent = slot.wrapper.data();
    if (kind == "Text") {
      auto *label = new QLabel(parent);
      label->setWordWrap(true);
      label->setTextFormat(Qt::PlainText);
      return label;
    }
    if (kind == "Image" || kind == "Icon")
      return new QtImage(parent);
    if (kind == "Video" || kind == "AudioPlayer")
      return new QtPlayer(kind == "Video", parent);
    if (kind == "Divider")
      return new QFrame(parent);
    if (kind == "Tabs") {
      auto *tabs = new QTabWidget(parent);
      connect(tabs, &QTabWidget::currentChanged, this,
              [this] { schedule_refresh(); });
      return tabs;
    }
    if (kind == "Row" || kind == "Column" || kind == "Card" || kind == "List") {
      QWidget *container = new QFrame(parent);
      const int pad = kind == "Card" ? 12 : 0;
      if (kind == "Card")
        static_cast<QFrame *>(container)->setFrameShape(QFrame::StyledPanel);
      slot.body = new QVBoxLayout(container);
      slot.body->setContentsMargins(pad, pad, pad, pad);
      slot.body->setSpacing(0);
      if (kind == "List") {
        auto *view = new QScrollArea(parent);
        view->setWidgetResizable(true);
        view->setFrameShape(QFrame::NoFrame);
        view->setWidget(container);
        return view;
      }
      return container;
    }
    if (kind == "Button" || kind == "Modal") {
      auto *button = new QPushButton(parent);
      slot.body = new QVBoxLayout(button);
      slot.body->setContentsMargins(0, 0, 0, 0);
      if (kind == "Modal") {
        auto *dialog = new QDialog(button);
        slot.dialog = dialog;
        dialog->setWindowModality(Qt::WindowModal);
        auto *l = new QVBoxLayout(dialog);
        auto *buttons = new QDialogButtonBox(QDialogButtonBox::Close, dialog);
        connect(buttons, &QDialogButtonBox::rejected, dialog, &QDialog::reject);
        l->addWidget(buttons);
        connect(button, &QPushButton::clicked, dialog, [this, dialog] {
          dialog->open();
          refresh();
        });
        connect(dialog, &QDialog::finished, this,
                [this] { schedule_refresh(); });
      } else
        connect(button, &QPushButton::clicked, this, [this, key] {
          if (auto action = panel.activate_instance(surface, *key))
            send(*action);
        });
      return button;
    }
    if (kind == "TextField") {
      if (slot.type.endsWith("/long")) {
        auto *edit = new QPlainTextEdit(parent);
        connect(edit, &QPlainTextEdit::textChanged, this, [this, key, edit] {
          this->edit(*key, edit->toPlainText().toStdString());
        });
        return edit;
      }
      auto *edit = new QLineEdit(parent);
      new QDoubleValidator(edit);
      connect(
          edit, &QLineEdit::textEdited, this,
          [this, key](const QString &v) { this->edit(*key, v.toStdString()); });
      return edit;
    }
    if (kind == "CheckBox") {
      auto *check = new QCheckBox(parent);
      connect(check, &QCheckBox::toggled, this,
              [this, key](bool b) { edit(*key, b); });
      return check;
    }
    if (kind == "Slider") {
      auto *slider = new QSlider(Qt::Horizontal, parent);
      connect(slider, &QSlider::valueChanged, this, [this, key, slider](int x) {
        auto lo = slider->property("minimumValue").toDouble(),
             hi = slider->property("maximumValue").toDouble();
        const double fraction = double(x) / slider->maximum();
        if (hi >= lo)
          edit(*key, std::clamp(lo * (1. - fraction) + hi * fraction, lo, hi));
      });
      return slider;
    }
    if (kind == "ChoicePicker") {
      auto *container = new QWidget(parent);
      slot.body = new QVBoxLayout(container);
      slot.body->setContentsMargins(0, 0, 0, 0);
      slot.filter = new QLineEdit(container);
      slot.filter->setPlaceholderText(tr("Filter options"));
      slot.body->addWidget(slot.filter);
      auto *list = new QListWidget(container);
      slot.body->addWidget(list);
      connect(slot.filter, &QLineEdit::textChanged, list,
              [list](const QString &filter) {
                for (int i = 0; i < list->count(); i++)
                  list->item(i)->setHidden(!list->item(i)->text().contains(
                      filter, Qt::CaseInsensitive));
              });
      connect(list, &QListWidget::itemChanged, this,
              [this, key, list](QListWidgetItem *item) {
                Json::Value values(Json::arrayValue);
                if (list->property("multiple").toBool()) {
                  for (int i = 0; i < list->count(); i++)
                    if (list->item(i)->checkState() == Qt::Checked)
                      values.append(list->item(i)
                                        ->data(Qt::UserRole)
                                        .toString()
                                        .toStdString());
                } else
                  values.append(
                      item->data(Qt::UserRole).toString().toStdString());
                edit(*key, values);
              });
      connect(list, &QListWidget::itemClicked, list,
              [list](QListWidgetItem *item) {
                if (list->property("chips").toBool())
                  item->setCheckState(item->checkState() == Qt::Checked
                                          ? Qt::Unchecked
                                          : Qt::Checked);
              });
      return container;
    }
    if (kind == "DateTimeInput") {
      auto *picker = new ClockEdit(parent);
#if QT_VERSION >= QT_VERSION_CHECK(6, 7, 0)
      picker->setTimeZone(QTimeZone::UTC);
#else
      picker->setTimeSpec(Qt::UTC);
#endif
      picker->submit = [this, key, picker](QDateTime dt) {
        const auto next = picker->candidate(panel, dt);
        if (edit(*key, next))
          picker->accept(dt, next);
        else
          picker->reject(panel.edit_error());
      };
      connect(picker, &QDateTimeEdit::dateTimeChanged, this, picker->submit);
      return picker;
    }
    return new QWidget(parent);
  }

  void configure_choices(Slot &slot, const Json::Value &p) {
    auto *list = slot.control->findChild<QListWidget *>();
    const QSignalBlocker block(list);
    bool chips = p["displayStyle"] == "chips",
         multiple = p["variant"] == "multipleSelection";
    list->setProperty("multiple", multiple);
    list->setProperty("chips", chips);
    list->setViewMode(chips ? QListView::IconMode : QListView::ListMode);
    list->setMovement(QListView::Static);
    list->setWrapping(chips);
    list->setSelectionMode(QAbstractItemView::NoSelection);
    slot.filter->setVisible(flag(p, "filterable"));
    list->clear();
    for (const auto &option : p["options"]) {
      auto *item = new QListWidgetItem(qtext(option, "label"), list);
      item->setData(Qt::UserRole, qtext(option, "value"));
      item->setCheckState(selected(p["value"], str(option, "value"))
                              ? Qt::Checked
                              : Qt::Unchecked);
      item->setFlags(chips ? (item->flags() & ~Qt::ItemIsUserCheckable)
                           : (item->flags() | Qt::ItemIsUserCheckable));
      if (chips && item->checkState() == Qt::Checked) {
        item->setBackground(palette().highlight());
        item->setForeground(palette().highlightedText());
      }
      item->setHidden(
          flag(p, "filterable") &&
          !item->text().contains(slot.filter->text(), Qt::CaseInsensitive));
    }
    if (flag(p, "filterable"))
      focusable(slot.filter);
    focusable(list);
  }

public:
  QtPanel(Panel &panel, std::string surface,
          std::function<void(std::string)> send, QWidget *parent = nullptr)
      : QWidget(parent), panel(panel), surface(std::move(surface)),
        send(std::move(send)), rows(new QVBoxLayout(this)),
        tabAnchor(new QWidget(this)) {
    rows->setContentsMargins(0, 0, 0, 0);
    tabAnchor->setFocusPolicy(Qt::TabFocus);
    tabAnchor->hide();
    refresh();
  }
  void refresh() {
    live.clear();
    order.clear();
    empty_layout(rows);
    const auto tree = parse_json(panel.tree_json(surface));
    const auto theme = parse_json(panel.theme_json(surface));
    primary = QColor(qtext(theme, "primaryColor"));
    auto colors =
        parentWidget() ? parentWidget()->palette() : QApplication::palette();
    if (primary.isValid())
      colors.setColor(QPalette::Highlight, primary);
    if (colors != palette())
      setPalette(colors);
    if (!tree.isNull())
      if (auto *header = render(theme_header(theme), this)) {
        header->setSizePolicy(QSizePolicy::Preferred, QSizePolicy::Maximum);
        rows->addWidget(header);
        header->show();
      }
    if (auto *root = render(tree, this)) {
      rows->addWidget(root);
      root->show();
    }
    for (auto it = slots_.begin(); it != slots_.end();) {
      if (!live.count(it->first)) {
        if (it->second.wrapper) {
          it->second.wrapper->hide();
          it->second.wrapper->deleteLater();
        }
        it = slots_.erase(it);
      } else
        ++it;
    }
    QWidget *previous = tabAnchor;
    for (auto *widget : order) {
      if (widget->window() == window()) {
        setTabOrder(previous, widget);
        previous = widget;
      }
    }
  }
};
} // namespace omochi
