#include "catalog_fixture.hpp"
#include "qt_panel.hpp"
#include <QElapsedTimer>
#include <QTextDocument>
#include <QThread>
#include <iostream>

template <class T>
static T *control(QWidget &view, const char *id, int occurrence = 0) {
  for (auto *node : view.findChildren<QWidget *>()) {
    if (node->property("componentId").toString() == id && occurrence-- == 0)
      for (auto *candidate : node->findChildren<QObject *>())
        if (auto *widget = dynamic_cast<T *>(candidate))
          return widget;
  }
  throw std::runtime_error(std::string("Missing control: ") + id);
}
static void check_accessibility(omochi::Panel &panel, omochi::QtPanel &view) {
  auto patch = omochi::parse_json(R"({
    "version":"1.0","updateComponents":{"surfaceId":"main","components":[
      {"id":"root","component":"Column","children":["status"],
       "@accessibility":{"hidden":true,"live":"polite"}},
      {"id":"status","component":"Text","text":"Waiting",
       "@accessibility":{"hidden":false}}
    ]}})");
  auto &components = patch["updateComponents"]["components"];
  auto update = [&](const char *text) {
    components[1u]["text"] = text;
    panel.apply(omochi::json_wire(patch));
    view.refresh();
  };
  update("Waiting");
  QApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
  const auto tree = omochi::parse_json(panel.tree_json("main"));
  auto *status =
      view.findChild<QWidget *>(omochi::qtext(tree["children"][0u], "viewKey"));
  require(status && status->isVisible(), "hidden removed the visual content");
  auto *access = QAccessible::queryAccessibleInterface(status);
  require(access && access->state().invisible && access->childCount() == 0 &&
              !access->child(0),
          "hidden left descendants in the accessibility tree");
#if QT_VERSION >= QT_VERSION_CHECK(6, 8, 0)
  using Mode = QAccessible::AnnouncementPoliteness;
  static std::vector<std::pair<QString, Mode>> announcements;
  const bool active = QAccessible::isActive();
  QAccessible::setActive(true);
  const auto previous =
      QAccessible::installUpdateHandler([](QAccessibleEvent *event) {
        if (event->type() == QAccessible::Announcement) {
          auto *message = static_cast<QAccessibleAnnouncementEvent *>(event);
          announcements.emplace_back(message->message(), message->politeness());
        }
      });
#endif
  update("Hidden");
  components[0u]["@accessibility"]["hidden"] = false;
  update("Hidden");
  require(!access->state().invisible && access->childCount() > 0,
          "visible update failed to restore the accessibility tree");
#if QT_VERSION >= QT_VERSION_CHECK(6, 8, 0)
  update("Ready");
  view.refresh();
  components[1u]["@accessibility"]["live"] = "assertive";
  update("Attention");
  components[1u]["@accessibility"]["live"] = "off";
  update("Quiet");
  QAccessible::installUpdateHandler(previous);
  QAccessible::setActive(active);
  require(announcements.size() == 2 &&
              announcements[0] ==
                  std::make_pair(QString("Ready"), Mode::Polite) &&
              announcements[1] ==
                  std::make_pair(QString("Attention"), Mode::Assertive),
          "unexpected Qt live region announcements");
#endif
}

static void check_button_names(omochi::Panel &panel, omochi::QtPanel &view) {
  auto patch = omochi::parse_json(R"({
    "version":"1.0","updateComponents":{"surfaceId":"main","components":[
      {"id":"root","component":"Column","children":["button","popup"]},
      {"id":"button","component":"Button","child":"aux","action":{"event":{"name":"save"}}},
      {"id":"aux","component":"Text","text":"補足","@accessibility":{"hidden":true}},
      {"id":"popup","component":"Modal","trigger":"open","content":"aux"},
      {"id":"open","component":"Button","child":"caption","action":{"event":{"name":"open"}},
       "@accessibility":{"hidden":true}},
      {"id":"caption","component":"Text","text":"Open"}
    ]}})");
  auto update = [&] {
    panel.apply(omochi::json_wire(patch));
    view.refresh();
    QApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
  };
  update();
  auto *button = control<QPushButton>(view, "button");
  auto *trigger = control<QPushButton>(view, "popup");
  auto *buttonAccess = QAccessible::queryAccessibleInterface(button);
  auto *triggerAccess = QAccessible::queryAccessibleInterface(trigger);
  auto *triggerGroup =
      QAccessible::queryAccessibleInterface(trigger->parentWidget());
  auto visible = [](QPushButton *control, const QString &caption) {
    if (control->isVisible() && control->text() == caption)
      return true;
    for (auto *label : control->findChildren<QLabel *>())
      if (label->isVisible() && label->text() == caption)
        return true;
    return false;
  };
  require(visible(button, "補足") && visible(trigger, "Open"),
          "hidden button captions stopped rendering");
  require(buttonAccess->text(QAccessible::Name).isEmpty() &&
              triggerAccess->text(QAccessible::Name).isEmpty(),
          "Qt exposed a hidden caption as an implicit button name");
  require(triggerGroup->state().invisible && !triggerGroup->childCount(),
          "hidden modal trigger remained in the accessibility tree");
  auto &components = patch["updateComponents"]["components"];
  components[1u]["@accessibility"]["label"] = "Save";
  components[4u]["@accessibility"]["hidden"] = false;
  update();
  require(buttonAccess->text(QAccessible::Name) == "Save" &&
              !triggerGroup->state().invisible &&
              triggerAccess->text(QAccessible::Name) == "Open",
          "explicit name or visible trigger caption was suppressed");
  components[1u].removeMember("@accessibility");
  components[2u]["@accessibility"]["hidden"] = false;
  update();
  require(buttonAccess->text(QAccessible::Name) == "補足",
          "Qt failed to restore a visible automatic caption");
  components[4u]["@accessibility"]["label"] = "Open form";
  components[5u]["@accessibility"]["hidden"] = true;
  update();
  require(visible(trigger, "Open") && trigger->text().isEmpty() &&
              triggerAccess->text(QAccessible::Name) == "Open form",
          "Qt lost the explicit modal trigger label for a hidden caption");
}

int main(int argc, char **argv) {
  QApplication app(argc, argv);
  try {
    omochi::Panel panel;
    load_catalog(panel, argv[1], true);
    std::vector<Json::Value> events;
    omochi::QtPanel view(panel, "main", [&](auto wire) {
      events.push_back(omochi::parse_json(wire));
    });
    view.resize(640, 720);
    view.show();
    app.processEvents();
    bool saw_name = false;
    for (auto *label : view.findChildren<QLabel *>())
      if (label->isVisible() && label->text() == "Contacts agent")
        saw_name = true;
    require(saw_name &&
                control<omochi::QtImage>(view, "~theme/icon")->isVisible(),
            "theme identity header missing");
    auto *first = control<QLineEdit>(view, "name"),
         *second = control<QLineEdit>(view, "name", 1);
    require(first->text() == "Aki" && second->text() == "Ren",
            "list instances are not independent");
    auto *save = control<QPushButton>(view, "save", 1);
    auto type = [&](QString value) {
      second->setText(value);
      second->textEdited(value);
      app.processEvents();
    };
    type("");
    require(!save->isEnabled(), "required check did not disable Save");
    type("Rin");
    require(save->isEnabled(), "valid edit did not enable Save");
    control<QCheckBox>(view, "opt", 1)->click();
    auto *picker = control<QListWidget>(view, "choices", 1);
    picker->item(0)->setCheckState(Qt::Checked);
    control<QDateTimeEdit>(view, "date", 1)->setDate(QDate(2030, 5, 12));
    control<QSlider>(view, "slider", 1)->setValue(2500);
    app.processEvents();
    save->click();
    require(events.size() == 1, "save did not send exactly once");
    const auto &contact = events[0]["action"]["context"]["contact"];
    require(contact["name"] == "Rin" && contact["subscribed"] == true &&
                contact["channels"][0u] == "mail" &&
                contact["volume"].asDouble() == .25 &&
                contact["date"] == "2030-05-12",
            "form did not update the row-local action context");
    require(first->text() == "Aki", "editing second row changed first row");
    auto *dialog = control<QDialog>(view, "modal");
    require(!dialog->isVisible(), "modal opened before its trigger");
    control<QPushButton>(view, "modal")->click();
    app.processEvents();
    require(dialog->isVisible() && dialog->findChild<QLabel *>(),
            "modal did not render its content");
    require(events.size() == 1, "trigger dispatched an action");
    dialog->reject();
    app.processEvents();
    auto *tabs = control<QTabWidget>(view, "tabs");
    require(tabs->count() == 2, "missing tab");
    tabs->setCurrentIndex(1);
    app.processEvents();
    require(control<omochi::QtImage>(view, "image")->isVisible(),
            "image tab did not become visible");
    require(control<QVideoWidget>(view, "video")->isVisible(),
            "video output missing");
    // Exercise the actual Qt decoder with a silent, one-second mono PCM WAV.
    QByteArray wav =
        QByteArray::fromHex("52494646643e000057415645666d7420100000000100010040"
                            "1f0000803e00000200100064617461803e0000");
    wav += QByteArray(16000, 0);
    Json::Value audio;
    audio["id"] = "audio";
    audio["component"] = "AudioPlayer";
    audio["url"] = "data:audio/wav;base64," + wav.toBase64().toStdString();
    Json::Value patch;
    patch["version"] = "1.0";
    patch["updateComponents"]["surfaceId"] = "main";
    patch["updateComponents"]["components"].append(audio);
    panel.apply(omochi::json_wire(patch));
    view.refresh();
    auto *player = control<QMediaPlayer>(view, "audio");
    QElapsedTimer timer;
    timer.start();
    while (player->duration() == 0 && timer.elapsed() < 5000) {
      app.processEvents();
      QThread::msleep(5);
    }
    require(player->duration() == 1000,
            "native media player did not decode the WAV");
    control<QPushButton>(view, "audio")->click();
    require(player->playbackState() == QMediaPlayer::PlayingState,
            "Play button did not start playback");
    player->setPosition(500);
    require(player->position() >= 500, "player did not seek");
    panel.apply(
        R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Row","children":["computed","formatted"]},{"id":"computed","component":"TextField","label":"Computed","value":{"@call":"formatString","args":{"value":"fixed"}}},{"id":"formatted","component":"Text","@metadata":{"extensions":{"omochiMarkdown":true}},"text":"**日 *月*** and `code`"}]}})");
    view.refresh();
    auto *computed = control<QLineEdit>(view, "computed");
    require(!computed->isEnabled() && computed->text() == "fixed",
            "computed field accepted edits");
    auto *wrapper = view.findChild<QWidget *>(QString::fromStdString(
        omochi::parse_json(panel.tree_json("main"))["children"][1u]["viewKey"]
            .asString()));
    bool formatted = false;
    for (auto *label : wrapper->findChildren<QLabel *>())
      if (label->textFormat() == Qt::RichText) {
        QTextDocument doc;
        doc.setHtml(label->text());
        formatted = doc.toPlainText() == "日 月 and code" &&
                    label->text().contains("<i>") &&
                    label->text().contains("<code>");
      }
    require(formatted, "Qt lost inline Markdown styling");
    panel.apply(
        R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"computed","component":"TextField","label":"Editable","value":{"@path":"/name"}}]}})");
    view.refresh();
    app.sendPostedEvents(nullptr, QEvent::DeferredDelete);
    require(control<QLineEdit>(view, "computed")->isEnabled(),
            "field did not become editable after rebinding");
    panel.apply(
        R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Button","child":"formatted","variant":"primary","action":{"event":{"name":"submit"}}}]}})");
    view.refresh();
    app.sendPostedEvents(nullptr, QEvent::DeferredDelete);
    auto *primary = control<QPushButton>(view, "root");
    bool saw_contrast = false;
    for (auto *label : primary->findChildren<QLabel *>())
      if (label->isVisible() && label->textFormat() == Qt::RichText)
        saw_contrast = label->palette().color(label->foregroundRole()) ==
                       QColor(Qt::white);
    require(saw_contrast,
            "formatted primary button label lost its contrast color");
    check_accessibility(panel, view);
    check_button_names(panel, view);
    return 0;
  } catch (const std::exception &e) {
    std::cerr << e.what() << '\n';
    return 1;
  }
}
