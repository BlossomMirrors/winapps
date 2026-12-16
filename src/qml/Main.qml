import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import winapps
import org.kde.kirigami as Kirigami
import org.kde.ki18n as KI18n

Kirigami.ApplicationWindow {
    id: root

    title: i18n("WinApps")

    Component.onCompleted: {
        Qt.application.domain = "blossomos.org"
        Qt.application.version = "0.1.0"
        if (Library.startupFile.length > 0) {
            openFile(Library.startupFile)
        }
    }

    function openFile(file) {
        Library.prepare(file)
        if (Library.stagedJson !== "null") {
            importWindowComponent.createObject(root).open()
        }
    }

    KI18n.KLocalizedQmlContext {
        id: localized
        translationDomain: "winapps"
    }

    // Kirigami Addons and our pages call these unqualified and qtbridge cannot make KLocalizedQmlContext the root context object
    function i18n() { return localized.i18n(...arguments) }
    function i18np() { return localized.i18np(...arguments) }
    function i18nd() { return localized.i18nd(...arguments) }
    function i18ndc() { return localized.i18ndc(...arguments) }
    function i18ndp() { return localized.i18ndp(...arguments) }

    function statusText(json) {
        const status = JSON.parse(json)
        switch (status.kind) {
        case "checking": return i18n("Checking %1...", status.name)
        case "installing": return i18n("Installing %1...", status.name)
        case "winetricks": return i18n("Windows components for %1...", status.name)
        case "downloading": return i18n("Downloading %1", status.name)
        case "downloadingPercent": return i18n("downloading %1%", status.percent)
        case "fetchingChecksum": return i18n("preparing the download")
        case "verifying": return i18n("checking the download")
        case "unpackingPercent": return i18n("unpacking %1%", status.percent)
        case "ready": return i18n("%1 is ready", status.name)
        case "creatingPrefix": return i18n("Preparing the installation folder")
        case "extracting": return i18n("Unpacking %1", status.name)
        case "script": return status.text
        }
        return ""
    }

    function receivedText() {
        return i18n("%1 · %2/s",
            Qt.locale().formattedDataSize(Library.received, 1),
            Qt.locale().formattedDataSize(Library.rate, 1))
    }

    minimumWidth: Kirigami.Units.gridUnit * 30
    minimumHeight: Kirigami.Units.gridUnit * 24
    width: Kirigami.Units.gridUnit * 44
    height: Kirigami.Units.gridUnit * 32

    Component { id: aboutPage; AboutPage { } }
    Component { id: debugPage; DebugPage { } }
    Component { id: settingsPage; SettingsPage { } }

    Component { id: importWindowComponent; ImportWindow { } }

    FileDialog {
        id: scriptDialog
        title: i18n("WinApps - Select script")
        nameFilters: [
            i18n("Script file (*.yml *.yaml *.json)"),
            i18n("All files (*)")
        ]
        onAccepted: root.openFile(selectedFile.toString())
    }

    Controls.Popup {
        id: updateScreen

        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        modal: true
        closePolicy: Controls.Popup.NoAutoClose
        visible: Library.preparing
        padding: Kirigami.Units.largeSpacing * 2

        ColumnLayout {
            spacing: Kirigami.Units.largeSpacing

            Controls.ProgressBar {
                Layout.alignment: Qt.AlignHCenter
                Layout.preferredWidth: Kirigami.Units.gridUnit * 22
                indeterminate: Library.progress < 0
                from: 0
                to: 1
                value: Library.progress
            }

            Kirigami.Heading {
                Layout.alignment: Qt.AlignHCenter
                level: 3
                text: i18n("Updating the compatibility tool")
            }

            Controls.Label {
                Layout.alignment: Qt.AlignHCenter
                Layout.maximumWidth: Kirigami.Units.gridUnit * 26
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.WordWrap
                text: Library.status.length > 0
                    ? statusText(Library.status)
                    : i18n("Checking for updates...")
            }

            Controls.Label {
                Layout.alignment: Qt.AlignHCenter
                Layout.maximumWidth: Kirigami.Units.gridUnit * 26
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.WordWrap
                color: Kirigami.Theme.disabledTextColor
                font: Kirigami.Theme.smallFont
                text: i18n("The app starts as soon as this is done.")
            }
        }
    }

    pageStack.initialPage: LibraryPage {
        onImportRequested: importWindowComponent.createObject(root).open()
    }

    globalDrawer: Kirigami.GlobalDrawer {
        isMenu: true
        actions: [
            Kirigami.Action {
                icon.name: "run-install-symbolic"
                text: i18n("Install from a script file")
                tooltip: i18n("Installs a program with a script file from this computer")
                enabled: !Library.busy
                onTriggered: scriptDialog.open()
            },
            Kirigami.Action {
                icon.name: "settings-configure"
                text: i18n("Settings")
                onTriggered: pageStack.pushDialogLayer(settingsPage, {}, {
                    width: Kirigami.Units.gridUnit * 34,
                    height: Kirigami.Units.gridUnit * 24,
                    title: i18n("Settings")
                })
            },
            Kirigami.Action {
                icon.name: "tools-report-bug-symbolic"
                text: i18n("Debugging")
                onTriggered: pageStack.pushDialogLayer(debugPage, {}, {
                    width: Kirigami.Units.gridUnit * 36,
                    height: Kirigami.Units.gridUnit * 38,
                    title: i18n("Debugging")
                })
            },
            Kirigami.Action {
                icon.name: "help-about-symbolic"
                text: i18n("About Arc WinApps")
                onTriggered: pageStack.pushDialogLayer(aboutPage, {
                    width: root.width
                }, {
                    width: Kirigami.Units.gridUnit * 33,
                    height: Kirigami.Units.gridUnit * 35,
                    title: i18n("About Arc WinApps")
                })
            }
        ]
    }
}
