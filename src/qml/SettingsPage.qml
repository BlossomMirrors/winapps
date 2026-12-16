import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import winapps
import org.kde.kirigami as Kirigami
import org.kde.kirigamiaddons.delegates as Delegates
import org.kde.kirigamiaddons.formcard as FormCard

FormCard.FormCardPage {
    id: page

    title: i18n("Settings")

    readonly property var protonTools: JSON.parse(Library.protonTools()).map(tool => Object.assign(tool, {
        label: tool.newest ? i18n("%1 (newest release)", tool.label) : tool.label
    }))

    FolderDialog {
        id: prefixRootDialog
        title: i18n("WinApps - Where should new apps be installed?")
        currentFolder: "file://" + Library.prefixRoot
        onAccepted: Library.prefixRoot = decodeURIComponent(selectedFolder.toString().replace("file://", ""))
    }

    FolderDialog {
        id: importPrefixDialog
        title: i18n("WinApps - Pick the folder with the installed programs")
        currentFolder: "file://" + Library.prefixRoot
        onAccepted: programPicker.load(selectedFolder.toString())
    }

    Kirigami.Dialog {
        id: programPicker

        property var scan: null
        property var picked: []

        readonly property var apps: scan ? scan.apps : []
        readonly property int pickedCount: picked.filter(wanted => wanted).length

        function load(folder) {
            const found = JSON.parse(Library.scanPrefix(folder))
            picked = found ? found.apps.map(() => true) : []
            scan = found
            groupField.text = found ? found.group : ""
            open()
        }

        title: i18n("Import programs")
        preferredWidth: Kirigami.Units.gridUnit * 28
        standardButtons: Kirigami.Dialog.Cancel
        onClosed: Library.discardScan()
        customFooterActions: [
            Kirigami.Action {
                icon.name: "list-add-symbolic"
                text: i18n("Add to library")
                enabled: programPicker.pickedCount > 0
                onTriggered: {
                    const chosen = programPicker.apps.filter((app, index) => programPicker.picked[index])
                    Library.importPrefix(programPicker.scan.prefix, JSON.stringify(chosen),
                        groupField.text, desktopEntriesSwitch.checked)
                    programPicker.close()
                }
            }
        ]

        ColumnLayout {
            spacing: 0

            Controls.Label {
                Layout.fillWidth: true
                Layout.margins: Kirigami.Units.largeSpacing
                visible: programPicker.apps.length === 0
                wrapMode: Text.WordWrap
                text: programPicker.scan === null
                    ? i18n("No installed Windows programs were found in this folder. Pick the folder that contains drive_c.")
                    : programPicker.scan.known > 0
                        ? i18n("Every program in this folder is already in the library.")
                        : i18n("No programs were found in the Start menu of this folder.")
            }

            Repeater {
                model: programPicker.apps

                FormCard.FormCheckDelegate {
                    required property var modelData
                    required property int index

                    text: modelData.name
                    description: modelData.description.length > 0
                        ? modelData.description
                        : modelData.exe
                    icon.name: modelData.icon.length > 0 ? "" : "application-x-ms-dos-executable"
                    icon.source: modelData.icon.length > 0 ? "file://" + modelData.icon : ""
                    icon.width: Kirigami.Units.iconSizes.medium
                    icon.height: Kirigami.Units.iconSizes.medium
                    checked: true
                    onToggled: {
                        const picked = programPicker.picked.slice()
                        picked[index] = checked
                        programPicker.picked = picked
                    }
                }
            }

            FormCard.FormDelegateSeparator {
                visible: groupField.visible
            }

            FormCard.FormTextFieldDelegate {
                id: groupField
                visible: programPicker.pickedCount + (programPicker.scan ? programPicker.scan.known : 0) > 1
                label: i18n("Group name")
                description: i18n("Programs from this folder share one card in the library.")
            }

            FormCard.FormDelegateSeparator {
                visible: programPicker.apps.length > 0
            }

            FormCard.FormSwitchDelegate {
                id: desktopEntriesSwitch
                visible: programPicker.apps.length > 0
                text: i18n("Create menu entries")
                description: i18n("Adds them to the application menu.")
                checked: true
            }
        }
    }

    FormCard.FormHeader {
        title: i18n("Compatibility")
    }

    FormCard.FormCard {
        FormCard.FormComboBoxDelegate {
            id: toolBox
            text: i18n("Compatibility tool")
            description: i18n("What runs Windows programs. Applies the next time a program starts.")
            textRole: "label"
            valueRole: "value"
            model: page.protonTools
            comboBoxDelegate: Delegates.RoundedItemDelegate {
                id: toolItem
                required property var model
                required property int index

                implicitWidth: ListView.view ? ListView.view.width : Kirigami.Units.gridUnit * 16
                text: model.label
                highlighted: toolBox.highlightedIndex === index
                contentItem: ToolRow { item: toolItem }
            }
            dialogDelegate: Delegates.RoundedItemDelegate {
                id: toolDialogItem
                required property var model
                required property int index

                implicitWidth: ListView.view ? ListView.view.width : Kirigami.Units.gridUnit * 16
                text: model.label
                contentItem: ToolRow { item: toolDialogItem }
                onClicked: {
                    toolBox.currentIndex = index
                    toolBox.activated(index)
                    toolBox.closeDialog()
                }
            }
            Component.onCompleted: {
                for (let i = 0; i < model.length; i++) {
                    if (model[i].value === Library.protonTool) {
                        currentIndex = i
                        break
                    }
                }
            }
            onActivated: Library.protonTool = currentValue
        }

        FormCard.FormDelegateSeparator { }

        FormCard.FormTextDelegate {
            text: i18n("Proton-Wineland version")
            description: Library.protonBuild.length > 0
                ? Library.protonBuild
                : i18n("Not downloaded yet")
        }

        FormCard.FormDelegateSeparator { }

        FormCard.FormSwitchDelegate {
            text: i18n("Keep it up to date")
            description: i18n("Checks for a newer Proton-Wineland before an app starts and installs it first.")
            enabled: Library.protonTool.length === 0
            checked: Library.autoUpdate
            onToggled: Library.autoUpdate = checked
        }

        FormCard.FormDelegateSeparator { }

        FormCard.FormSwitchDelegate {
            text: i18n("Run on Wayland")
            description: i18n("Turn it off if a program looks wrong or does not start.")
            checked: Library.wayland
            onToggled: Library.wayland = checked
        }

        FormCard.FormDelegateSeparator { }

        FormCard.FormSwitchDelegate {
            text: i18n("Match the desktop theme")
            description: i18n("Gives Windows programs the light or dark colours and the accent colour of the desktop.")
            checked: Library.followTheme
            onToggled: Library.followTheme = checked
        }

        FormCard.FormDelegateSeparator { }

        FormCard.FormButtonDelegate {
            icon.name: "cloud-download-symbolic"
            text: i18n("Check now")
            description: Library.preparing && Library.status.length > 0
                ? statusText(Library.status)
                : i18n("Downloads the newest Proton-Wineland right away.")
            enabled: !Library.busy && !Library.preparing
            onClicked: Library.ensureProton()
        }
    }

    FormCard.FormHeader {
        title: i18n("Storage")
    }

    FormCard.FormCard {
        FormCard.FormButtonDelegate {
            icon.name: "folder-symbolic"
            text: i18n("Default install location")
            description: Library.prefixRoot
            onClicked: prefixRootDialog.open()
        }

        FormCard.FormDelegateSeparator { }

        FormCard.FormTextDelegate {
            text: i18n("Each app can take up several GB. New installs suggest this folder, and you can still change it per app.")
        }

        FormCard.FormDelegateSeparator { }

        FormCard.FormButtonDelegate {
            icon.name: "document-import-symbolic"
            text: i18n("Import installed programs...")
            description: i18n("Adds programs that are already installed in another folder. A suite like Office shows up as Word, Excel and the rest.")
            onClicked: importPrefixDialog.open()
        }
    }

    component ToolRow: RowLayout {
        id: row

        required property var item

        spacing: Kirigami.Units.smallSpacing

        Delegates.DefaultContentItem {
            itemDelegate: row.item
            Layout.fillWidth: true
        }

        Kirigami.Badge {
            visible: row.item.model.recommended
            text: i18n("Recommended")
            type: Kirigami.Badge.Type.Positive
        }
    }
}
