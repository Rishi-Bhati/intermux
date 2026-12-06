function place(w) {
    if (w.caption == "Drag source") { w.frameGeometry = {x: 20, y: 20, width: 400, height: 300}; }
    if (w.caption == "Drop log") { w.frameGeometry = {x: 500, y: 20, width: 600, height: 300}; }
    print("window '" + w.caption + "' at " + w.frameGeometry.x + "," + w.frameGeometry.y + " " + w.frameGeometry.width + "x" + w.frameGeometry.height + " client " + w.clientGeometry.x + "," + w.clientGeometry.y);
}
workspace.windowList().forEach(place);
workspace.windowAdded.connect(place);
