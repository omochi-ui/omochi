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
        omochi::parse_json(panel.tree_json("main"))["children"][1u]["key"]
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
    require(computed->isEnabled(),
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
    return 0;
  } catch (const std::exception &e) {
    std::cerr << e.what() << '\n';
    return 1;
  }
}
