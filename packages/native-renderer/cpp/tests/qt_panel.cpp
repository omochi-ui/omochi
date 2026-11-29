#include "qt_panel.hpp"
#include "fixture.hpp"
#include <QApplication>
#include <QJsonDocument>
#include <QJsonObject>
#include <QKeyEvent>
#include <iostream>

static void press_space() {
  for (auto type : {QEvent::KeyPress, QEvent::KeyRelease}) {
    QKeyEvent event(type, Qt::Key_Space, Qt::NoModifier);
    QApplication::sendEvent(QApplication::focusWidget(), &event);
  }
}

static void check(bool condition, const char *message) {
  if (!condition)
    throw std::runtime_error(message);
}

int main(int argc, char **argv) {
  QApplication app(argc, argv);
  try {
    omochi::Panel panel;
    for (auto *message : fixture::initial)
      panel.apply(message);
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
    window.show();
    app.processEvents();
    auto *run = surface.findChild<QPushButton *>();
    check(run != nullptr, "the fixture did not render Run");
    run->setFocus();
    panel.apply(fixture::update);
    surface.refresh();
    app.processEvents();
    check(QApplication::focusWidget() == run,
          "a status update moved focus away from Run");
    press_space();
    check(actions.size() == 1 && host_clicks == 0, "Space missed Run");
    auto message =
        QJsonDocument::fromJson(QByteArray::fromStdString(actions[0]));
    check(message["action"].toObject()["sourceComponentId"] == "run",
          "Space activated the wrong component");

    host.setFocus();
    surface.refresh();
    check(host.hasFocus(), "refresh stole focus from the host");
    press_space();
    check(host_clicks == 1 && actions.size() == 1, "Space missed the host");

    run->setFocus();
    panel.apply(
        R"({"version":"v0.9","updateComponents":{"surfaceId":"main","components":[{"id":"run","component":"Button","child":"label","action":{"event":{"name":"run","context":{"input":{"path":"/later"}}}}}]}})");
    surface.refresh();
    check(!run->isEnabled() && !run->hasFocus(), "disabled Run kept focus");
    panel.apply(
        R"({"version":"v0.9","updateDataModel":{"surfaceId":"main","path":"/later","value":"ready"}})");
    surface.refresh();
    check(run->isEnabled() && host.hasFocus(), "enabling Run stole focus");

    run->setFocus();
    panel.apply(R"({"version":"v0.9","deleteSurface":{"surfaceId":"main"}})");
    surface.refresh();
    check(host.hasFocus(), "deleting the focused button lost host navigation");
    press_space();
    check(host_clicks == 2 && actions.size() == 1,
          "deleted Run intercepted Space");
  } catch (const std::exception &error) {
    std::cerr << error.what() << '\n';
    return 1;
  }
}
