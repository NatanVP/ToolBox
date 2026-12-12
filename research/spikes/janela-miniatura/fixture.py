"""Superfícies Wayland de conteúdo sintético, atualizadas a 15 fps."""
import os
from pathlib import Path
import sys

from PySide6.QtCore import QRect, QTimer
from PySide6.QtGui import QColor, QPainter
from PySide6.QtWidgets import QApplication, QWidget


class Window(QWidget):
    def __init__(self, index):
        super().__init__()
        self.index = index
        self.phase = 0
        self.setWindowTitle(f"ToolBox Spike {index}")
        self.resize(960, 540)

    def paintEvent(self, event):
        painter = QPainter(self)
        r = 32 + 10 * self.index
        g = 75 + (self.index * 37) % 120
        b = 185 - (self.index * 17) % 100
        painter.fillRect(self.rect(), QColor(r, g, b))
        painter.fillRect(QRect(self.width() // 2, 0, self.width(), self.height()),
                         QColor(16 * self.phase, 100, 222))


def animate(windows):
    for window in windows:
        window.phase = (window.phase + 1) % 16
        window.update()


if __name__ == "__main__":
    app = QApplication(sys.argv)
    windows = [Window(index) for index in range(int(os.environ.get("SPIKE_WINDOWS", "8")))]
    for window in windows:
        window.show()
    timer = QTimer()
    timer.timeout.connect(lambda: animate(windows))
    timer.start(67)
    QTimer.singleShot(250, lambda: (Path(os.environ["SPIKE_RUNTIME"]).parent /
                                   "fixture-ready").touch())
    sys.exit(app.exec())
