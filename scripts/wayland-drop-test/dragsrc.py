import sys
from PyQt6.QtWidgets import QApplication, QLabel
from PyQt6.QtCore import QMimeData, QUrl, Qt
from PyQt6.QtGui import QDrag

class W(QLabel):
    def __init__(s):
        super().__init__("drag me")
        s.setWindowTitle("Drag source")
        s.resize(400, 300)
        s.start = None
    def mousePressEvent(s, e):
        s.start = e.position()
    def mouseMoveEvent(s, e):
        if s.start is None or (e.position() - s.start).manhattanLength() < 5:
            return
        s.start = None
        m = QMimeData()
        m.setUrls([QUrl(u) for u in sys.argv[1:]])
        d = QDrag(s)
        d.setMimeData(m)
        r = d.exec(Qt.DropAction.CopyAction | Qt.DropAction.MoveAction | Qt.DropAction.LinkAction, Qt.DropAction.CopyAction)
        print("source: drag result", r, flush=True)

app = QApplication(sys.argv)
w = W(); w.show()
app.exec()
