import QtQuick 2.0
import calamares.slideshow 1.0

Presentation {
    id: presentation

    Slide {
        anchors.fill: parent
        Rectangle {
            anchors.fill: parent
            color: "#14161e"
            Column {
                anchors.centerIn: parent
                spacing: 14
                Text {
                    anchors.horizontalCenter: parent.horizontalCenter
                    text: "Installing Kanso OS"
                    color: "#eef1f6"
                    font.pixelSize: 24
                    font.bold: true
                }
                Text {
                    anchors.horizontalCenter: parent.horizontalCenter
                    text: "Offline deployment · Classic Wayfire Stacking · True Acrylic Blur · Btrfs Snapshots"
                    color: "#a2abb9"
                    font.pixelSize: 13
                }
            }
        }
    }
}
