#include "example_fixture.hpp"
#include "qt_panel.hpp"
#include <QApplication>
#include <iostream>

int main(int argc, char **argv) {
  QApplication app(argc, argv);
  omochi::Panel panel;
  auto update = fixture::load(panel, argc, argv);
  QWidget window;
  window.setWindowTitle("Omochi Qt");
  QVBoxLayout layout(&window);
  QPushButton host("Host button (0)");
  int count = 0;
  QObject::connect(&host, &QPushButton::clicked, [&] {
    host.setText(QString("Host button (%1)").arg(++count));
  });
  layout.addWidget(&host);
  omochi::QtPanel surface(panel, "main", [&](std::string action) {
    std::cout << action << std::endl;
    if (!update.empty())
      panel.apply(update);
    surface.refresh();
  });
  layout.addWidget(&surface);
  if (argc > 1)
    window.resize(720, 700);
  window.show();
  return app.exec();
}
