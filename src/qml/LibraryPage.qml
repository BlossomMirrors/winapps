import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import winapps
import org.kde.kirigami as Kirigami
import org.kde.kirigamiaddons.formcard as FormCard

Kirigami.ScrollablePage {
    id: page

    title: i18n("Library")

    readonly property var entries: Library.entriesJson.length > 0
        ? JSON.parse(Library.entriesJson)
        : []

    readonly property var groups: {
        const found = []
        const byKey = {}
        for (const entry of entries) {
            const key = entry.group.length > 0 ? entry.prefix + "\n" + entry.group : "\n" + entry.id
            if (byKey[key] === undefined) {
                byKey[key] = { key: key, name: entry.group, apps: [] }
                found.push(byKey[key])
            }
            byKey[key].apps.push(entry)
        }
        return found
    }

    property var opened: []

    function toggleGroup(key) {
        opened = opened.indexOf(key) >= 0
            ? opened.filter(other => other !== key)
            : opened.concat([key])
    }

    signal importRequested()

    actions: [
        Kirigami.Action {
            icon.name: "list-add-symbolic"
            text: i18n("Import")
            enabled: !Library.busy
            onTriggered: importDialog.open()
        }
    ]

    header: Controls.ToolBar {
        visible: Library.busy
        contentItem: RowLayout {
            spacing: Kirigami.Units.largeSpacing

            Controls.BusyIndicator {
                running: Library.busy
                implicitWidth: Kirigami.Units.iconSizes.smallMedium
                implicitHeight: Kirigami.Units.iconSizes.smallMedium
            }

            Controls.Label {
                Layout.fillWidth: true
                elide: Text.ElideRight
                text: Library.status.length > 0 ? statusText(Library.status) : i18n("Working...")
            }

            Controls.Label {
                visible: Library.rate > 0
                text: receivedText()
            }

            Controls.ProgressBar {
                visible: Library.progress >= 0 || Library.rate > 0
                Layout.preferredWidth: Kirigami.Units.gridUnit * 10
                indeterminate: Library.progress < 0
                from: 0
                to: 1
                value: Library.progress
            }

            Controls.Button {
                text: i18n("Cancel")
                icon.name: "dialog-cancel"
                onClicked: Library.cancel()
            }
        }
    }

    FileDialog {
        id: importDialog
        title: i18n("WinApps - Pick a Windows program or installer")
        nameFilters: [
            i18n("Windows programs and installers (*.exe *.msi)"),
            i18n("Programs (*.exe)"),
            i18n("Installer packages (*.msi)"),
            i18n("All files (*)")
        ]
        onAccepted: {
            Library.prepare(selectedFile.toString())
            if (Library.stagedJson !== "null") {
                page.importRequested()
            }
        }
    }

    Kirigami.PlaceholderMessage {
        anchors.centerIn: parent
        width: parent.width - Kirigami.Units.gridUnit * 4
        visible: page.entries.length === 0
        icon.name: "application-x-ms-dos-executable"
        text: i18n("No apps yet")
        explanation: i18n("Import a Windows program to run it, or an installer to set it up first.")

        helpfulAction: Kirigami.Action {
            icon.name: "list-add-symbolic"
            text: i18n("Import")
            onTriggered: importDialog.open()
        }
    }

    ColumnLayout {
        width: parent.width
        spacing: 0
        visible: page.entries.length > 0

        Repeater {
            model: page.groups

            FormCard.FormCard {
                id: card

                required property var modelData

                readonly property bool suite: modelData.apps.length > 1
                readonly property bool open: page.opened.indexOf(modelData.key) >= 0

                Layout.topMargin: Kirigami.Units.largeSpacing

                FormCard.AbstractFormDelegate {
                    visible: card.suite
                    onClicked: page.toggleGroup(card.modelData.key)
                    contentItem: RowLayout {
                        spacing: Kirigami.Units.largeSpacing

                        GridLayout {
                            columns: 2
                            rowSpacing: Math.round(Kirigami.Units.smallSpacing / 2)
                            columnSpacing: Math.round(Kirigami.Units.smallSpacing / 2)
                            Layout.preferredWidth: Kirigami.Units.iconSizes.large
                            Layout.preferredHeight: Kirigami.Units.iconSizes.large

                            Repeater {
                                model: card.modelData.apps.slice(0, 4)

                                Kirigami.Icon {
                                    required property var modelData

                                    source: modelData.icon.length > 0
                                        ? "file://" + modelData.icon
                                        : "application-x-ms-dos-executable"
                                    Layout.preferredWidth: Kirigami.Units.iconSizes.smallMedium
                                    Layout.preferredHeight: Kirigami.Units.iconSizes.smallMedium
                                }
                            }
                        }

                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0

                            Controls.Label {
                                Layout.fillWidth: true
                                text: card.modelData.name
                                elide: Text.ElideRight
                            }

                            Controls.Label {
                                Layout.fillWidth: true
                                elide: Text.ElideRight
                                color: Kirigami.Theme.disabledTextColor
                                font: Kirigami.Theme.smallFont
                                text: i18np("%1 program", "%1 programs", card.modelData.apps.length)
                            }
                        }

                        FormCard.FormArrow {
                            direction: card.open ? Qt.UpArrow : Qt.DownArrow
                        }
                    }
                }

                Repeater {
                    model: !card.suite || card.open ? card.modelData.apps : []

                    ColumnLayout {
                        required property var modelData

                        Layout.fillWidth: true
                        spacing: 0

                        FormCard.FormDelegateSeparator {
                            visible: card.suite
                        }

                        FormCard.AbstractFormDelegate {
                            Layout.fillWidth: true
                            background: null
                            contentItem: RowLayout {
                                spacing: Kirigami.Units.largeSpacing

                                Kirigami.Icon {
                                    source: modelData.icon.length > 0
                                        ? "file://" + modelData.icon
                                        : "application-x-ms-dos-executable"
                                    Layout.preferredWidth: card.suite
                                        ? Kirigami.Units.iconSizes.medium
                                        : Kirigami.Units.iconSizes.large
                                    Layout.preferredHeight: Layout.preferredWidth
                                }

                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 0

                                    Controls.Label {
                                        Layout.fillWidth: true
                                        text: modelData.name
                                        elide: Text.ElideRight
                                    }

                                    Controls.Label {
                                        Layout.fillWidth: true
                                        elide: Text.ElideMiddle
                                        color: Kirigami.Theme.disabledTextColor
                                        font: Kirigami.Theme.smallFont
                                        text: modelData.exe.length > 0
                                            ? modelData.exe
                                            : i18n("No program picked yet")
                                    }
                                }

                                Controls.Button {
                                    text: i18n("Play")
                                    icon.name: "media-playback-start-symbolic"
                                    enabled: !Library.busy && modelData.exe.length > 0
                                    onClicked: Library.launch(modelData.id)
                                }

                                Controls.ToolButton {
                                    icon.name: "overflow-menu"
                                    onClicked: appMenu.popup()

                                    Controls.Menu {
                                        id: appMenu

                                        Controls.MenuItem {
                                            text: i18n("Pick program...")
                                            onTriggered: {
                                                exePicker.appId = modelData.id
                                                exePicker.options = JSON.parse(Library.candidates(modelData.id))
                                                exePicker.open()
                                            }
                                        }
                                        Controls.MenuItem {
                                            text: i18n("Run installer again")
                                            enabled: !Library.busy && modelData.kind === "installer"
                                            onTriggered: Library.runInstaller(modelData.id)
                                        }
                                        Controls.MenuItem {
                                            text: modelData.shortcut
                                                ? i18n("Remove menu entry")
                                                : i18n("Create menu entry")
                                            onTriggered: Library.setShortcut(modelData.id, !modelData.shortcut)
                                        }
                                        Controls.MenuSeparator { }
                                        Controls.MenuItem {
                                            text: i18n("Install Windows components...")
                                            enabled: !Library.busy
                                            onTriggered: Library.winetricks(modelData.id)
                                        }
                                        Controls.MenuItem {
                                            text: i18n("Open installation folder")
                                            onTriggered: Library.openPrefix(modelData.id)
                                        }
                                        Controls.MenuSeparator { }
                                        Controls.MenuItem {
                                            text: modelData.kind === "imported"
                                                ? i18n("Remove...")
                                                : i18n("Uninstall...")
                                            icon.name: "edit-delete-symbolic"
                                            onTriggered: {
                                                uninstallPrompt.appId = modelData.id
                                                uninstallPrompt.appName = modelData.name
                                                uninstallPrompt.appPrefix = modelData.prefix
                                                uninstallPrompt.appKind = modelData.kind
                                                uninstallPrompt.open()
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    Kirigami.PromptDialog {
        id: uninstallPrompt

        property string appId: ""
        property string appName: ""
        property string appPrefix: ""
        property string appKind: ""

        readonly property var sharing: page.entries
            .filter(entry => entry.prefix === appPrefix && entry.id !== appId)
            .map(entry => entry.name)
        readonly property bool keepsPrefix: sharing.length > 0 || appKind === "imported"

        title: keepsPrefix
            ? i18n("Remove %1?", appName)
            : i18n("Uninstall %1?", appName)
        subtitle: sharing.length > 0
            ? i18n("This removes it from the library and deletes its menu entry. The installation folder stays because these apps still use it: %1\n\n%2", sharing.join(", "), appPrefix)
            : appKind === "imported"
                ? i18n("This removes it from the library and deletes its menu entry. The installation folder was imported and stays where it is.\n\n%1", appPrefix)
                : i18n("This deletes the program, its installation folder and its menu entry. Saved files and settings in that folder are deleted too.\n\n%1", appPrefix)
        standardButtons: Kirigami.Dialog.Cancel

        footerLeadingComponent: Controls.Button {
            text: uninstallPrompt.keepsPrefix ? i18n("Remove") : i18n("Uninstall")
            icon.name: "edit-delete-symbolic"
            icon.color: Kirigami.Theme.negativeTextColor
            palette.buttonText: Kirigami.Theme.negativeTextColor
            onClicked: {
                Library.uninstall(uninstallPrompt.appId)
                uninstallPrompt.close()
            }
        }
    }

    Kirigami.Dialog {
        id: exePicker

        property string appId: ""
        property var options: []

        title: i18n("Pick the program to start")
        standardButtons: Kirigami.Dialog.Cancel
        preferredWidth: Kirigami.Units.gridUnit * 30

        ColumnLayout {
            spacing: 0

            Controls.Label {
                Layout.fillWidth: true
                Layout.margins: Kirigami.Units.largeSpacing
                visible: exePicker.options.length === 0
                wrapMode: Text.WordWrap
                text: i18n("No programs found yet. Run the installer first.")
            }

            Repeater {
                model: exePicker.options

                Controls.ItemDelegate {
                    required property string modelData

                    Layout.fillWidth: true
                    text: modelData
                    onClicked: {
                        Library.setExe(exePicker.appId, modelData)
                        exePicker.close()
                    }
                }
            }
        }
    }
}
