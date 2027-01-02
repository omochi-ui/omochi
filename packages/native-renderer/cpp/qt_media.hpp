#pragma once
#include "catalog.hpp"
#include "media.hpp"
#include <QAudioOutput>
#include <QBuffer>
#include <QFutureWatcher>
#include <QHBoxLayout>
#include <QLabel>
#include <QMediaPlayer>
#include <QPainter>
#include <QPainterPath>
#include <QPushButton>
#include <QSlider>
#include <QStackedLayout>
#include <QVBoxLayout>
#include <QVideoFrame>
#include <QVideoSink>
#include <QVideoWidget>
#include <QtConcurrent/QtConcurrentRun>

namespace omochi {
class QtImage : public QWidget {
  QString source, fit, variant;
  QImage image;
  quint64 generation = 0;
  std::shared_ptr<MediaRequest> request;

public:
  using QWidget::QWidget;
  ~QtImage() override {
    if (request)
      omochi_media_request_cancel(request.get());
  }
  void configure(const Json::Value &props, bool isIcon) {
    auto color = palette().color(QPalette::WindowText);
    const auto input = isIcon ? json_wire(props["name"]) : str(props, "url");
    const auto identity =
        QString::fromStdString(input) + (isIcon ? color.name() : QString());
    variant =
        isIcon ? "icon"
               : QString::fromStdString(str(props, "variant", "mediumFeature"));
    fit = QString::fromStdString(
        str(props, "fit", variant == "header" ? "cover" : "fill"));
    int h = variant == "icon"           ? 24
            : variant == "avatar"       ? 40
            : variant == "smallFeature" ? 100
            : variant == "largeFeature" ? 400
                                        : 200;
    setFixedHeight(h);
    if (variant == "icon" || variant == "avatar" || variant == "smallFeature")
      setFixedWidth(h);
    else {
      setMinimumWidth(1);
      setMaximumWidth(QWIDGETSIZE_MAX);
    }
    if (identity == source) {
      update();
      return;
    }
    if (request) {
      omochi_media_request_cancel(request.get());
      request.reset();
    }
    const auto revision = ++generation;
    source = identity;
    image = {};
    update();
    if (input.empty())
      return;
    auto *watcher = new QFutureWatcher<QImage>(this);
    connect(watcher, &QFutureWatcher<QImage>::finished, this,
            [this, watcher, revision] {
              if (revision == generation) {
                image = watcher->result();
                update();
              }
              watcher->deleteLater();
            });
    if (!isIcon)
      request = {omochi_media_request_new(), omochi_media_request_free};
    watcher->setFuture(QtConcurrent::run([=, pending = request] {
      auto pixels =
          isIcon ? load_icon(input, color.red(), color.green(), color.blue(), h)
                 : load_image(pending.get(), input);
      if (!pixels)
        return QImage();
      return QImage(pixels->data(), pixels->width(), pixels->height(),
                    QImage::Format_RGBA8888)
          .copy();
    }));
  }

protected:
  void paintEvent(QPaintEvent *) override {
    if (image.isNull())
      return;
    QPainter p(this);
    p.setRenderHint(QPainter::SmoothPixmapTransform);
    if (variant == "avatar") {
      QPainterPath circle;
      circle.addEllipse(rect());
      p.setClipPath(circle);
    }
    QSize size = image.size();
    if (fit == "fill")
      size = this->size();
    else if (fit == "cover")
      size.scale(this->size(), Qt::KeepAspectRatioByExpanding);
    else if (fit == "contain" ||
             (fit == "scaleDown" &&
              (size.width() > width() || size.height() > height())))
      size.scale(this->size(), Qt::KeepAspectRatio);
    QRect target(QPoint(0, 0), size);
    target.moveCenter(rect().center());
    p.drawImage(target, image);
  }
};

class QtPlayer : public QWidget {
  QMediaPlayer *player;
  QAudioOutput *audio;
  QBuffer *data;
  QString source;
  QStackedLayout *display{};
  QtImage *poster{};
  bool started = false;

public:
  QtPlayer(bool video, QWidget *parent)
      : QWidget(parent), player(new QMediaPlayer(this)),
        audio(new QAudioOutput(this)), data(new QBuffer(this)) {
    auto *layout = new QVBoxLayout(this);
    layout->setContentsMargins(0, 0, 0, 0);
    player->setAudioOutput(audio);
    if (video) {
      auto *screen = new QVideoWidget(this);
      screen->setMinimumSize(96, 64);
      display = new QStackedLayout;
      poster = new QtImage(this);
      display->addWidget(screen);
      display->addWidget(poster);
      layout->addLayout(display);
      player->setVideoOutput(screen);
      connect(screen->videoSink(), &QVideoSink::videoFrameChanged, this,
              [this](const QVideoFrame &frame) {
                if (frame.isValid() &&
                    (player->isPlaying() || player->position() > 0)) {
                  started = true;
                  display->setCurrentIndex(0);
                }
              });
    }
    auto *controls = new QHBoxLayout;
    auto *play = new QPushButton(tr("Play"), this);
    auto *seek = new QSlider(Qt::Horizontal, this);
    seek->setAccessibleName(tr("Playback position"));
    seek->setRange(0, 1000);
    seek->setEnabled(false);
    controls->addWidget(play);
    controls->addWidget(seek);
    layout->addLayout(controls);
    connect(play, &QPushButton::clicked, this, [this] {
      if (player->isPlaying())
        player->pause();
      else
        player->play();
    });
    connect(player, &QMediaPlayer::playingChanged, play, [play](bool playing) {
      play->setText(playing ? tr("Pause") : tr("Play"));
    });
    connect(player, &QMediaPlayer::seekableChanged, seek, &QWidget::setEnabled);
    connect(player, &QMediaPlayer::positionChanged, seek,
            [this, seek](qint64 pos) {
              if (!seek->isSliderDown() && player->duration() > 0)
                seek->setValue(int(1000. * pos / player->duration()));
            });
    connect(seek, &QSlider::sliderMoved, this, [this](int value) {
      player->setPosition(qint64(value / 1000. * player->duration()));
    });
    auto *error = new QLabel(this);
    error->setTextFormat(Qt::PlainText);
    layout->addWidget(error);
    error->hide();
    connect(player, &QMediaPlayer::errorOccurred, error,
            [error](QMediaPlayer::Error, const QString &why) {
              error->setText(why);
              error->show();
            });
    connect(player, &QMediaPlayer::sourceChanged, error,
            [error] { error->hide(); });
  }
  void configure(const Json::Value &props) {
    const auto url = QString::fromStdString(str(props, "url"));
    if (source != url)
      started = false;
    if (poster) {
      const auto input = started ? std::string() : str(props, "posterUrl");
      Json::Value image;
      image["url"] = input;
      image["fit"] = "contain";
      poster->configure(image, false);
      display->setCurrentIndex(input.empty() ? 0 : 1);
    }
    if (source == url)
      return;
    source = url;
    player->stop();
    player->setSource({});
    data->close();
    data->setData({});
    QUrl parsed(url);
    if ((parsed.scheme() == "http" || parsed.scheme() == "https") &&
        !parsed.host().isEmpty())
      player->setSource(parsed);
    else if (parsed.scheme() == "data") {
      auto comma = url.indexOf(',');
      if (comma < 0)
        return;
      auto encoded =
          QByteArray::fromPercentEncoding(url.mid(comma + 1).toLatin1());
      data->setData(url.left(comma).endsWith(";base64", Qt::CaseInsensitive)
                        ? QByteArray::fromBase64(encoded)
                        : encoded);
      data->open(QIODevice::ReadOnly);
      player->setSourceDevice(data);
    }
  }
};
} // namespace omochi
