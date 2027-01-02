#include "qt_panel.hpp"
#include "fixture.hpp"
#include <QApplication>
#include <QCalendarWidget>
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

static void check_scalar_editor() {
  omochi::Panel panel;
  panel.apply(
      R"({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json","dataModel":{"items":["a"]},"components":[{"id":"root","component":"List","children":{"componentId":"row","path":"/items"}},{"id":"row","component":"Column","children":["field"]},{"id":"field","component":"TextField","label":"Edit","placeholder":"Example","value":{"@path":"."}}]}})");
  omochi::QtPanel view(panel, "main", [](std::string) {});
  view.show();
  auto field = [&] {
    return omochi::parse_json(
        panel.tree_json("main"))["children"][0]["children"][0];
  };
  const auto before = field();
  auto *editor = view.findChild<QLineEdit *>();
  check(editor && editor->text() == "a", "missing scalar editor");
  check(editor->placeholderText() == "Example", "missing placeholder");
  editor->setFocus();
  editor->end(false);
  QApplication::processEvents();
  for (auto ch : {"b", "c"}) {
    QKeyEvent event(QEvent::KeyPress, 0, Qt::NoModifier, ch);
    QApplication::sendEvent(editor, &event);
    check(editor->hasFocus() && before["viewKey"].isString() &&
              field()["viewKey"] == before["viewKey"],
          "scalar edit remounted the active field");
  }
  QApplication::processEvents();
  check(editor->hasFocus() && field()["props"]["value"] == "abc",
        "second keystroke was lost");
  check(!panel.edit_instance("main", before["key"].asString(), R"("stale")"),
        "expired callback was accepted");
  panel.apply(
      R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"field","component":"TextField","variant":"longText","label":"Edit","placeholder":{"@path":"."},"value":""}]}})");
  view.refresh();
  auto *multiline = view.findChild<QPlainTextEdit *>();
  check(multiline && multiline->placeholderText() == "abc",
        "missing resolved multiline placeholder");
}

static void check_deleted_row_cancels_checkbox_press() {
  omochi::Panel panel;
  panel.apply(R"({
    "version":"1.0","createSurface":{"surfaceId":"main",
    "catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
    "dataModel":{"groups":{"A":{"ok":false},"B":{"ok":false}}},
    "components":[
      {"id":"root","component":"Column","children":["list","first","sibling","save"]},
      {"id":"list","component":"List","children":{"componentId":"text","path":"/groups"}},
      {"id":"text","component":"Text","text":"Row"},
      {"id":"first","component":"CheckBox","label":"A","value":{"@path":"/groups/A/ok"}},
      {"id":"sibling","component":"CheckBox","label":"B","value":{"@path":"/groups/B/ok"}},
      {"id":"save","component":"Button","child":"label","action":{"event":{
        "name":"save","context":{"groups":{"@path":"/groups"}}}}},
      {"id":"label","component":"Text","text":"Save"}
    ]}})");
  omochi::QtPanel view(panel, "main", [](std::string) {});
  view.show();
  QApplication::processEvents();
  auto controls = [&] {
    return omochi::parse_json(panel.tree_json("main"))["children"];
  };
  auto box = [&](const Json::Value &node) {
    const auto *wrapper =
        view.findChild<QWidget *>(omochi::qtext(node, "viewKey"));
    return wrapper ? wrapper->findChild<QCheckBox *>() : nullptr;
  };
  const auto before = controls();
  auto *pressed = box(before[1]);
  auto *sibling = box(before[2]);
  check(pressed && sibling, "missing checkboxes");
  pressed->setFocus();
  QApplication::processEvents();
  send_key(QEvent::KeyPress, Qt::Key_Space);
  check(pressed->isDown(), "Space did not press the checkbox");
  panel.apply(R"({"version":"1.0","updateDataModel":{
    "surfaceId":"main","path":"/groups/A","value":null}})");
  view.refresh();

  const auto after = controls();
  auto *replacement = box(after[1]);
  check(replacement && box(after[2]) == sibling, "sibling checkbox remounted");
  QKeyEvent released(QEvent::KeyRelease, Qt::Key_Space, Qt::NoModifier);
  QApplication::sendEvent(replacement, &released);
  const auto groups = omochi::parse_json(
      panel.action("main", "save"))["action"]["context"]["groups"];
  check(groups.size() == 1 && groups["B"]["ok"] == false,
        "releasing Space resurrected the retired row");
  check(before[1]["viewKey"] != after[1]["viewKey"],
        "the retired checkbox kept its presentation lifetime");
}

enum class IdentityChange { Direct, Indirect, Row, Collection, Overwrite };

static void check_restored_id_cancels_checkbox_press(IdentityChange change) {
  const bool overwrite = change == IdentityChange::Overwrite;
  const bool indirect = !overwrite && change != IdentityChange::Direct;
  omochi::Panel panel;
  panel.apply(R"({
    "version":"1.0","createSurface":{"surfaceId":"main",
    "catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
    "dataModel":{"groups":[{"id":"A","ok":false}],"orders":[{"id":"X"}]},
    "components":[
      {"id":"root","component":"Column","children":["identity","flag","save"]},
      {"id":"orders","component":"List","children":{"path":"/orders","componentId":"identity"}},
      {"id":"identity","component":"TextField","label":"ID","value":{"@path":"/groups/0/id"}},
      {"id":"flag","component":"CheckBox","label":"Flag","value":{"@path":"/groups/0/ok"}},
      {"id":"save","component":"Button","child":"label","action":{"event":{
        "name":"save","context":{"groups":{"@path":"/groups"}}}}},
      {"id":"label","component":"Text","text":"Save"}
    ]}})");
  if (indirect) {
    panel.apply(
        R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
      {"id":"root","component":"Column","children":["orders","flag","save"]}
    ]}})");
  }
  if (change == IdentityChange::Collection || overwrite) {
    panel.apply(
        R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
      {"id":"identity","component":"TextField","label":"ID","value":{"@path":"/groups"}}
    ]}})");
  } else if (change == IdentityChange::Row) {
    panel.apply(
        R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
      {"id":"identity","component":"TextField","label":"ID","value":{"@path":"/groups/0"}}
    ]}})");
  }
  auto write = [&]() {
    check(panel.edit("main", "identity", R"("B")"),
          "could not set the temporary ID");
  };
  if (!overwrite) write();
  int toggled = 0;
  omochi::QtPanel view(panel, "main", [](std::string) {});
  view.show();
  QApplication::processEvents();
  auto *pressed = view.findChild<QCheckBox *>();
  check(pressed, "missing checkbox for the temporary ID");
  pressed->setFocus();
  QApplication::processEvents();
  send_key(QEvent::KeyPress, Qt::Key_Space);
  check(pressed->isDown(), "Space did not press the temporary checkbox");
  if (overwrite) {
    write();
  } else if (indirect) {
    panel.apply(R"({"version":"1.0","updateDataModel":{
      "surfaceId":"main","path":"/orders/0/id","value":"Y"}})");
  } else {
    panel.apply(R"({"version":"1.0","updateDataModel":{
      "surfaceId":"main","path":"/groups/0/id","value":"A"}})");
  }
  view.refresh();
  auto *replacement = view.findChild<QCheckBox *>();
  check(replacement, "missing checkbox for the restored ID");
  QObject::connect(replacement, &QCheckBox::toggled, &view,
                   [&](bool) { ++toggled; });
  QKeyEvent released(QEvent::KeyRelease, Qt::Key_Space, Qt::NoModifier);
  QApplication::sendEvent(replacement, &released);
  check(toggled == 0, "Space transferred to a different record");
  if (overwrite) return;
  const auto row = omochi::parse_json(
      panel.action("main", "save"))["action"]["context"]["groups"][0];
  check(row["id"] == "A" && row["ok"] == false,
        "the temporary checkbox press transferred to the restored ID");
}

static void check_daily_time_limit() {
  omochi::Panel panel;
  panel.apply(R"({
    "version":"1.0","createSurface":{"surfaceId":"main",
    "catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
    "components":[{"id":"root","component":"DateTimeInput","enableDate":true,
        "enableTime":true,"value":"2026-12-21T14:00:00Z","max":"15:30:00Z"}]}})");
  omochi::QtPanel view(panel, "main", [](std::string) {});
  auto *picker = view.findChild<QDateTimeEdit *>();
  check(picker && picker->time() == QTime(14, 0), "missing UTC editor");
  picker->setTime(QTime(16, 0));
  check(picker->time() == QTime(14, 0), "rejected time remained visible");
  QApplication::processEvents();
  check(picker->accessibleDescription().contains("outside"),
        "missing time error");
  picker->setTime(QTime(15, 30));
  QApplication::processEvents();
  check(picker->accessibleDescription().isEmpty() &&
            omochi::parse_json(panel.tree_json("main"))["props"]["value"] ==
                "2026-12-21T15:30:00Z",
        "valid daily endpoint lost the clock or zone");

  panel.apply(R"({
    "version":"1.0","updateComponents":{"surfaceId":"main",
    "components":[{"id":"root","component":"DateTimeInput","enableDate":true,
        "enableTime":true,"value":"2026-12-21T09:45:00Z","min":"09:45:00Z","max":"10:15:00Z"}]}})");
  view.refresh();
  view.show();
  picker->setFocus();
  QApplication::processEvents();
  auto step = [&](Qt::Key key, const QString &expected) {
    const auto section = picker->currentSection();
    press(key);
    QApplication::processEvents();
    check(picker->currentSection() == section,
          "refresh moved the active section");
    const auto wall = picker->dateTime().toString(picker->displayFormat());
    check(wall == expected.left(wall.size()).replace('T', ' ') &&
              omochi::parse_json(panel.tree_json("main"))["props"]["value"] ==
                  expected.toStdString(),
          "date/time step changed the wrong field or lost the bound");
  };
  picker->setCurrentSection(QDateTimeEdit::MinuteSection);
  step(Qt::Key_Down, "2026-12-21T09:45:00Z");
  step(Qt::Key_Down, "2026-12-21T09:45:00Z");
  step(Qt::Key_Up, "2026-12-21T09:46:00Z");
  step(Qt::Key_Up, "2026-12-21T09:47:00Z");
  picker->setCurrentSection(QDateTimeEdit::HourSection);
  step(Qt::Key_Up, "2026-12-21T10:15:00Z");
  step(Qt::Key_Down, "2026-12-21T09:45:00Z");

  auto range = [&](bool date, const QString &lo, const QString &hi) {
    Json::Value message = omochi::parse_json(
        R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"DateTimeInput","enableTime":true}]}})");
    auto &field = message["updateComponents"]["components"][0];
    field["enableDate"] = date;
    field["value"] = field["min"] = lo.toStdString();
    field["max"] = hi.toStdString();
    panel.apply(message.toStyledString());
    view.refresh();
    QApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
    picker = view.findChild<QDateTimeEdit *>();
    check(picker, "clock editor lost after update");
    picker->setFocus();
    QApplication::processEvents();
  };
  for (bool date : {false, true}) {
    const QString prefix = date ? "2026-12-21T" : "";
    range(date, prefix + "09:45:00Z", prefix + "10:15:00Z");
    picker->setCurrentSection(QDateTimeEdit::HourSection);
    step(Qt::Key_Up, prefix + "10:15:00Z");
    picker->setTime(QTime(9, 30));
    QApplication::processEvents();
    check(picker->time() == QTime(10, 15) &&
              picker->accessibleDescription().contains("outside"),
          "direct edit outside the limit was not rejected");
    step(Qt::Key_Down, prefix + "09:45:00Z");
    range(date, prefix + "09:45:00.900Z", prefix + "09:45:01.500Z");
    picker->setCurrentSection(QDateTimeEdit::SecondSection);
    step(Qt::Key_Up, prefix + "09:45:01.500Z");
    step(Qt::Key_Down, prefix + "09:45:00.900Z");
  }
}

static void check_date_confirmation() {
  const QDate onlyDay(2026, 12, 11);
  for (bool keyboard : {false, true}) {
    omochi::Panel panel;
    panel.apply(R"({
      "version":"1.0","createSurface":{"surfaceId":"main",
      "catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
      "dataModel":{"day":"2026-12-09"},
      "components":[{"id":"root","component":"Column","children":["date","save"]},
        {"id":"date","component":"DateTimeInput","enableDate":true,"enableTime":false,"value":{"@path":"/day"}},
        {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"day":{"@path":"/day"}}}}},
        {"id":"label","component":"Text","text":"Save"}]}})");
    omochi::QtPanel view(panel, "main", [](std::string) {});
    view.show();
    auto *picker = view.findChild<QDateTimeEdit *>();
    check(picker && picker->date() == onlyDay.addDays(-2),
          "missing date editor");
    picker->setDate(onlyDay.addDays(-1));
    QApplication::processEvents();
    panel.apply(R"({
      "version":"1.0","updateComponents":{"surfaceId":"main",
      "components":[{"id":"date","component":"DateTimeInput","enableDate":true,"enableTime":false,
        "value":{"@path":"/day"},"min":"2026-12-11","max":"2026-12-11"}]}})");
    view.refresh();
    picker->setFocus();
    QApplication::processEvents();
    picker->clearFocus();
    QApplication::processEvents();
    check(picker->date() == onlyDay && !panel.can_activate("main", "save"),
          "date was confirmed without user input");
    const auto notice = picker->accessibleDescription();
    if (keyboard) {
      picker->setFocus();
      press(Qt::Key_Return);
    } else {
      picker->calendarWidget()->clicked(onlyDay);
    }
    QApplication::processEvents();
    check(panel.can_activate("main", "save") &&
              omochi::parse_json(panel.action(
                  "main", "save"))["action"]["context"]["day"] == "2026-12-11",
          "could not confirm the only available date");
    check(notice.contains("2026-12-10") &&
              !picker->accessibleDescription().contains("2026-12-10"),
          "incorrect warning for a clamped date");
  }
}

static void check_slider_steps() {
  omochi::Panel panel;
  panel.apply(
      R"({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json","components":[{"id":"root","component":"Slider","max":100,"value":20,"steps":5}]}})");
  omochi::QtPanel view(panel, "main", [](std::string) {});
  auto *slider = view.findChild<QSlider *>();
  check(slider && slider->maximum() == 5 && slider->value() == 1,
        "initial slider divisions missing");
  check(panel.edit("main", "root", "53") &&
            omochi::parse_json(panel.tree_json("main"))["props"]["value"]
                    .asDouble() == 60.,
        "FFI edit did not snap to the nearest division");
  panel.apply(
      R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Slider","min":0.25,"max":1.25,"value":0.5,"steps":4}]}})");
  view.refresh();
  check(slider->maximum() == 4 && slider->value() == 1,
        "slider divisions did not update");
  slider->triggerAction(QAbstractSlider::SliderSingleStepAdd);
  check(omochi::parse_json(panel.tree_json("main"))["props"]["value"]
                .asDouble() == 0.75,
        "Qt single step did not update the value");
  panel.apply(
      R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Slider","min":-1,"max":0.1,"value":-1,"steps":5}]}})");
  view.refresh();
  slider->setValue(slider->maximum());
  check(omochi::parse_json(panel.tree_json("main"))["props"]["value"]
                .asDouble() == 0.1,
        "Qt could not select the exact decimal maximum");
  panel.apply(
      R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Slider","min":-1e308,"max":1e308,"value":1e308,"steps":2}]}})");
  view.refresh();
  check(slider->value() == 2, "Qt overflowed positioning the maximum");
  slider->triggerAction(QAbstractSlider::SliderSingleStepSub);
  check(omochi::parse_json(panel.tree_json("main"))["props"]["value"]
                .asDouble() == 0.,
        "Qt could not select the midpoint of a wide range");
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
    check_scalar_editor();
    check_deleted_row_cancels_checkbox_press();
    for (auto change : {IdentityChange::Direct, IdentityChange::Indirect,
                        IdentityChange::Row, IdentityChange::Collection,
                        IdentityChange::Overwrite})
      check_restored_id_cancels_checkbox_press(change);
    check_slider_steps();
    check_daily_time_limit();
    check_date_confirmation();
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
        R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"run","component":"Button","child":"label","action":{"event":{"name":"run","context":{"input":{"@path":"/later"}}}}}]}})");
    surface.refresh();
    // Changing the action retires the previous button and its held press.
    app.sendPostedEvents(nullptr, QEvent::DeferredDelete);
    run = surface.findChild<QPushButton *>();
    check(run && !run->isEnabled() && !run->hasFocus(),
          "disabled Run kept focus");
    panel.apply(
        R"({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/later","value":"ready"}})");
    surface.refresh();
    check(run->isEnabled() && after.hasFocus(), "enabling Run stole focus");

    tab_to("Host");
    tab_to("Run");
    panel.apply(
        R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Column","children":["first","run"]},{"id":"first","component":"Button","child":"firstLabel","action":{"event":{"name":"first"}}},{"id":"firstLabel","component":"Text","text":"First"}]}})");
    surface.refresh();
    app.processEvents();
    check(run->hasFocus(), "prepending a button moved focus away from Run");
    tab_to("After");
    tab_to("Host");
    tab_to("First");
    tab_to("Run");
    panel.apply(
        R"({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Column","children":["first","run","last"]},{"id":"last","component":"Button","child":"lastLabel","action":{"event":{"name":"last"}}},{"id":"lastLabel","component":"Text","text":"Last"}]}})");
    surface.refresh();
    app.processEvents();
    check(run->hasFocus(), "appending a button moved focus away from Run");
    tab_to("Last");
    tab_to("After");
    tab_to("Host");
    tab_to("First");
    tab_to("Run");
    panel.apply(R"({"version":"1.0","deleteSurface":{"surfaceId":"main"}})");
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
