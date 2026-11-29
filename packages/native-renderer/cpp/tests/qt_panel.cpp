#include "qt_panel.hpp"
#include "fixture.hpp"
#include <QApplication>
#include <QJsonDocument>
#include <QJsonObject>
#include <QKeyEvent>
#include <QPromise>
#include <iostream>

static void send_key(QEvent::Type type, Qt::Key key) {
  QKeyEvent event(type, key, Qt::NoModifier);
  QApplication::sendEvent(QApplication::focusWidget(), &event);
}

static void press(Qt::Key key) {
  send_key(QEvent::KeyPress, key);
  send_key(QEvent::KeyRelease, key);
}

static void check(bool condition, const char *message) {
  if (!condition)
    throw std::runtime_error(message);
}

static void tab_to(const char *label) {
  press(Qt::Key_Tab);
  auto *button = qobject_cast<QPushButton *>(QApplication::focusWidget());
  if (!button || button->text() != label)
    throw std::runtime_error(std::string("Tab missed ") + label);
}

// Deliver the old A completion after the new A has painted. The old download
// returns an empty image when cancelled, just as it would on a slow connection.
static void check_repeated_image_source() {
  omochi::QtImage image;
  Json::Value props;
  props["url"] = "data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/"
                 "svg'%20width='8'%20height='8'%3E%3Crect%20width='8'%20height="
                 "'8'%20fill='red'/%3E%3C/svg%3E";
  image.configure(props, false);
  auto *first = dynamic_cast<QFutureWatcher<QImage> *>(image.children().last());
  check(first, "missing first image watcher");
  QPromise<QImage> cancelled;
  cancelled.start();
  first->setFuture(cancelled.future());
  auto other = props;
  other["url"] = "";
  image.configure(other, false);
  image.configure(props, false);
  auto *last = dynamic_cast<QFutureWatcher<QImage> *>(image.children().last());
  check(last && last != first, "missing replacement image watcher");
  last->waitForFinished();
  QCoreApplication::sendPostedEvents(last, QEvent::FutureCallOut);
  cancelled.addResult(QImage());
  cancelled.finish();
  QCoreApplication::sendPostedEvents(first, QEvent::FutureCallOut);
  const auto pixels = image.grab().toImage();
  check(pixels.pixelColor(pixels.rect().center()) == QColor(Qt::red),
        "obsolete download cleared the current image");
}

int main(int argc, char **argv) {
  QApplication app(argc, argv);
  if (argc == 2) {
    omochi::QtImage image;
    Json::Value props;
    props["url"] = argv[1];
    image.configure(props, false);
    return std::cin.get() == '\n' ? 0 : 1;
  }
  try {
    check_repeated_image_source();
    omochi::Panel panel;
    QWidget window;
    QVBoxLayout layout(&window);
    QPushButton host("Host");
    layout.addWidget(&host);
    int host_clicks = 0;
    QObject::connect(&host, &QPushButton::clicked, [&] { ++host_clicks; });
    std::vector<std::string> actions;
    omochi::QtPanel surface(panel, "main", [&](std::string action) {
      actions.push_back(std::move(action));
    });
    layout.addWidget(&surface);
    QPushButton after("After");
    layout.addWidget(&after);
    window.show();
    app.processEvents();
    host.setFocus();
    tab_to("After");
    tab_to("Host");
    for (auto *message : fixture::initial)
      panel.apply(message);
    surface.refresh();
    app.processEvents();
    tab_to("Run");
    auto *run = surface.findChild<QPushButton *>();
    check(run && run->hasFocus(), "the fixture did not focus Run");
    send_key(QEvent::KeyPress, Qt::Key_Space);
    panel.apply(fixture::update);
    surface.refresh();
    app.processEvents();
    check(QApplication::focusWidget() == run,
          "a status update moved focus away from Run");
    send_key(QEvent::KeyRelease, Qt::Key_Space);
    check(actions.size() == 1 && host_clicks == 0, "Space missed Run");
    auto message =
        QJsonDocument::fromJson(QByteArray::fromStdString(actions[0]));
    check(message["action"].toObject()["sourceComponentId"] == "run",
          "Space activated the wrong component");

    tab_to("After");
    tab_to("Host");
    surface.refresh();
    check(host.hasFocus(), "refresh stole focus from the host");
    press(Qt::Key_Space);
    check(host_clicks == 1 && actions.size() == 1, "Space missed the host");

    tab_to("Run");
    panel.apply(
        R"({"version":"v0.9","updateComponents":{"surfaceId":"main","components":[{"id":"run","component":"Button","child":"label","action":{"event":{"name":"run","context":{"input":{"path":"/later"}}}}}]}})");
    surface.refresh();
    check(!run->isEnabled() && !run->hasFocus(), "disabled Run kept focus");
    panel.apply(
        R"({"version":"v0.9","updateDataModel":{"surfaceId":"main","path":"/later","value":"ready"}})");
    surface.refresh();
    check(run->isEnabled() && after.hasFocus(), "enabling Run stole focus");

    tab_to("Host");
    tab_to("Run");
    panel.apply(
        R"({"version":"v0.9","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Column","children":["first","run"]},{"id":"first","component":"Button","child":"first-label","action":{"event":{"name":"first"}}},{"id":"first-label","component":"Text","text":"First"}]}})");
    surface.refresh();
    app.processEvents();
    check(run->hasFocus(), "prepending a button moved focus away from Run");
    tab_to("After");
    tab_to("Host");
    tab_to("First");
    tab_to("Run");
    panel.apply(
        R"({"version":"v0.9","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Column","children":["first","run","last"]},{"id":"last","component":"Button","child":"last-label","action":{"event":{"name":"last"}}},{"id":"last-label","component":"Text","text":"Last"}]}})");
    surface.refresh();
    app.processEvents();
    check(run->hasFocus(), "appending a button moved focus away from Run");
    tab_to("Last");
    tab_to("After");
    tab_to("Host");
    tab_to("First");
    tab_to("Run");
    panel.apply(R"({"version":"v0.9","deleteSurface":{"surfaceId":"main"}})");
    surface.refresh();
    check(after.hasFocus(), "deleting the focused button lost host navigation");
    tab_to("Host");
    press(Qt::Key_Space);
    check(host_clicks == 2 && actions.size() == 1,
          "deleted Run intercepted Space");
  } catch (const std::exception &error) {
    std::cerr << error.what() << '\n';
    return 1;
  }
}
