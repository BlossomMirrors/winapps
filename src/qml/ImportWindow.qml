import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import winapps
import org.kde.kirigami as Kirigami
import org.kde.kirigamiaddons.formcard as FormCard

Kirigami.ApplicationWindow {
    id: window

    readonly property var staged: Library.stagedJson !== "null"
        ? JSON.parse(Library.stagedJson)
        : null
    readonly property bool recipe: staged !== null && staged.kind === "recipe"
    readonly property var prompt: Library.recipePrompt !== "null"
        ? JSON.parse(Library.recipePrompt)
        : null
    readonly property string promptTitle: prompt === null ? ""
        : prompt.kind === "disc" ? (prompt.message.length > 0 ? prompt.message
            : i18n("Insert the disc and click Autodetect, or use Browse to pick the disc yourself."))
        : prompt.kind !== "file" ? ""
        : prompt.title.length > 0 ? prompt.title
        : prompt.url.length > 0 ? i18n("Download from %1 and select the file here", prompt.url)
        : i18n("Please select file '%1'", prompt.id)
    property bool installing: false
    property bool asInstaller: true
    readonly property bool failed: installing && !Library.busy && !Library.preparing

    // the running flags change one after another when an install step hands over to the next
    onFailedChanged: Qt.callLater(() => {
        if (failed) {
            logSection.expanded = true
        }
    })

    title: installing ? i18n("Installing") : i18n("Import")

    width: Kirigami.Units.gridUnit * 32
    height: Kirigami.Units.gridUnit * 30
    minimumWidth: Kirigami.Units.gridUnit * 26
    minimumHeight: Kirigami.Units.gridUnit * 22

    flags: Qt.Dialog

    function commit() {
        if (recipe) {
            window.installing = true
            Library.commitRecipe(versionBox.currentIndex, rootButton.path, shortcutSwitch.checked,
                Math.round(Screen.width * Screen.devicePixelRatio),
                Math.round(Screen.height * Screen.devicePixelRatio))
        } else if (asInstaller) {
            window.installing = true
            Library.commitInstaller(nameField.text, rootButton.path,
                descriptionField.text, categoryBox.currentValue,
                umuIdField.text, umuIdField.store, shortcutSwitch.checked)
        } else {
            Library.commitPortable(nameField.text, descriptionField.text,
                categoryBox.currentValue, umuIdField.text, umuIdField.store,
                shortcutSwitch.checked)
            window.close()
        }
    }

    function open() {
        installing = false
        logSection.expanded = false
        nameField.text = staged ? staged.name : ""
        descriptionField.text = staged ? staged.description : ""
        categoryBox.currentIndex = 0
        umuIdField.text = staged ? staged.umu_id : ""
        umuIdField.store = staged ? staged.store : "none"
        asInstaller = !staged || staged.kind !== "portable"
        kindBox.currentIndex = asInstaller ? 0 : 1
        versionBox.currentIndex = 0
        rootButton.path = Library.prefixRoot
        Library.clearLog()
        show()
        raise()
        requestActivate()
    }

    function answerPath(url) {
        Library.answerPrompt(decodeURIComponent(url.toString().replace("file://", "")), true)
    }

    onPromptChanged: {
        if (prompt === null) {
            pathPrompt.close()
        } else if (prompt.kind === "path") {
            pathPrompt.open()
        } else if (prompt.kind === "menu") {
            menuBox.model = prompt.options
            menuBox.currentIndex =Math.max(0, prompt.options.findIndex(option => option.value === prompt.preselect))
        }
    }

    Connections {
        target: Library
        function onStagedJsonChanged() {
            if (window.installing && Library.stagedJson === "null") {
                window.installing = false
                window.close()
            }
        }
    }

    FolderDialog {
        id: discDialog
        title: i18n("Select the folder of the disc")
        onAccepted: window.answerPath(selectedFolder)
    }

    FileDialog {
        id: promptFileDialog
        title: window.prompt !== null && window.prompt.kind === "file" ? window.promptTitle : ""
        onAccepted: window.answerPath(selectedFile)
    }

    Kirigami.PromptDialog {
        id: pathPrompt
        title: i18n("Allow changes to another folder?")
        subtitle: window.prompt !== null && window.prompt.kind === "path"
            ? i18n("The installer wants to change files in:\n%1\n\nThis is outside the installation folder:\n%2\n\nDo you want to allow this?",
                window.prompt.path, window.prompt.dir)
            : ""
        standardButtons: Kirigami.Dialog.Yes | Kirigami.Dialog.No
        closePolicy: Controls.Popup.NoAutoClose
        onAccepted: Library.answerPrompt("allow", true)
        onRejected: Library.answerPrompt("", false)
    }

    FolderDialog {
        id: rootDialog
        title: i18n("WinApps - Where should the app be installed?")
        currentFolder: "file://" + rootButton.path
        onAccepted: rootButton.path = decodeURIComponent(selectedFolder.toString().replace("file://", ""))
    }

    onClosing: close => {
        if (installing && !failed) {
            Library.cancel()
        } else if (staged !== null) {
            Library.discardStaged()
        }
        window.destroy()
    }

    pageStack.initialPage: FormCard.FormCardPage {
        id: importPage

        title: window.installing ? i18n("Installing") : i18n("Import")

        // Kirigami.Action has no "primary" button
        footer: Controls.ToolBar {
            visible: !window.installing
            contentItem: RowLayout {
                Item { Layout.fillWidth: true }

                Controls.Button {
                    icon.name: window.asInstaller ? "run-install-symbolic" : "list-add-symbolic"
                    text: window.asInstaller ? i18n("Install") : i18n("Add to library")
                    enabled: !Library.busy && nameField.text.length > 0
                    highlighted: true
                    onClicked: window.commit()
                }
            }
        }

        FormCard.FormCard {
            Layout.topMargin: Kirigami.Units.largeSpacing

            FormCard.AbstractFormDelegate {
                background: null
                contentItem: RowLayout {
                    spacing: Kirigami.Units.largeSpacing

                    Kirigami.Icon {
                        source: window.staged && window.staged.icon.length > 0
                            ? "file://" + window.staged.icon
                            : "application-x-ms-dos-executable"
                        Layout.preferredWidth: Kirigami.Units.iconSizes.huge
                        Layout.preferredHeight: Kirigami.Units.iconSizes.huge
                    }

                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 0

                        Kirigami.Heading {
                            Layout.fillWidth: true
                            level: 2
                            elide: Text.ElideRight
                            text: nameField.text
                        }

                        Controls.Label {
                            Layout.fillWidth: true
                            elide: Text.ElideMiddle
                            color: Kirigami.Theme.disabledTextColor
                            font: Kirigami.Theme.smallFont
                            text: window.staged ? window.staged.source : ""
                        }
                    }
                }
            }
        }

        FormCard.FormHeader {
            title: i18n("Details")
            visible: !window.installing
        }

        FormCard.FormCard {
            visible: !window.installing

            FormCard.FormTextFieldDelegate {
                id: nameField
                label: i18n("Name")
                visible: !window.asInstaller
            }

            FormCard.FormDelegateSeparator { visible: !window.asInstaller }

            FormCard.FormTextFieldDelegate {
                id: descriptionField
                visible: !window.asInstaller
                label: i18n("Description")
                placeholderText: i18n("Shown in the application menu")
            }

            FormCard.FormDelegateSeparator { visible: !window.asInstaller }

            FormCard.FormComboBoxDelegate {
                id: categoryBox
                visible: !window.asInstaller
                text: i18n("Category")
                description: i18n("Where it lands in the application menu.")
                textRole: "label"
                valueRole: "value"
                model: [
                    { label: i18n("Utility"), value: "Utility;" },
                    { label: i18n("Graphics"), value: "Graphics;" },
                    { label: i18n("Office"), value: "Office;" },
                    { label: i18n("Audio and video"), value: "AudioVideo;" },
                    { label: i18n("Development"), value: "Development;" },
                    { label: i18n("Network"), value: "Network;" },
                    { label: i18n("System"), value: "System;" }
                ]
            }

            FormCard.FormDelegateSeparator { visible: !window.asInstaller }

            FormCard.FormTextFieldDelegate {
                id: umuIdField
                visible: !window.asInstaller

                property string store: "none"

                label: i18n("Known as")
                placeholderText: i18n("Leave empty if it is not a known title")
                onTextEdited: databaseHits.model = JSON.parse(Library.searchDatabase(text))
            }

            Repeater {
                id: databaseHits
                model: []

                FormCard.FormButtonDelegate {
                    required property var modelData

                    visible: !window.asInstaller
                    text: modelData.title
                    description: modelData.umu_id + "  ·  " + modelData.store
                    onClicked: {
                        umuIdField.text = modelData.umu_id
                        umuIdField.store = modelData.store
                        databaseHits.model = []
                    }
                }
            }

            FormCard.FormDelegateSeparator { }

            FormCard.FormComboBoxDelegate {
                id: versionBox
                visible: window.recipe && window.staged.versions.length > 1
                text: i18n("Version")
                model: window.recipe ? window.staged.versions : []
            }

            FormCard.FormDelegateSeparator { visible: versionBox.visible }

            FormCard.FormComboBoxDelegate {
                id: kindBox
                visible: !window.recipe
                text: i18n("Type")
                description: window.staged && window.staged.kind === "installer"
                    ? i18n("Detected as an installer")
                    : i18n("Detected as a standalone program")
                model: [i18n("Installer"), i18n("Standalone program")]
                onActivated: window.asInstaller = currentIndex === 0
            }

            FormCard.FormDelegateSeparator { visible: window.asInstaller && !window.recipe }

            FormCard.FormButtonDelegate {
                id: rootButton
                visible: window.asInstaller

                property string path: Library.prefixRoot

                icon.name: "folder-symbolic"
                text: i18n("Install to")
                description: path + "/" + (nameField.text.length > 0 ? nameField.text : "...")
                onClicked: rootDialog.open()
            }

            FormCard.FormDelegateSeparator { }

            FormCard.FormSwitchDelegate {
                id: shortcutSwitch
                text: i18n("Create a menu entry")
                description: i18n("Adds it to the application menu once it is ready.")
                checked: true
            }
        }

        FormCard.FormHeader {
            title: i18n("Progress")
            visible: window.installing
        }

        FormCard.FormCard {
            visible: window.installing

            FormCard.AbstractFormDelegate {
                background: null
                contentItem: RowLayout {
                    spacing: Kirigami.Units.largeSpacing

                    Controls.BusyIndicator {
                        running: !window.failed
                        implicitWidth: Kirigami.Units.iconSizes.medium
                        implicitHeight: Kirigami.Units.iconSizes.medium
                    }

                    Controls.Label {
                        Layout.fillWidth: true
                        elide: Text.ElideRight
                        text: window.failed ? Library.log.trim().split("\n").pop()
                            : Library.status.length > 0 ? statusText(Library.status) : i18n("Working...")
                    }

                    Controls.Button {
                        text: window.failed ? i18n("Close") : i18n("Cancel")
                        icon.name: window.failed ? "window-close" : "dialog-cancel"
                        onClicked: window.failed ? window.close() : Library.cancel()
                    }
                }
            }

            FormCard.AbstractFormDelegate {
                visible: Library.progress >= 0 || Library.rate > 0
                background: null
                contentItem: RowLayout {
                    spacing: Kirigami.Units.largeSpacing

                    Controls.ProgressBar {
                        Layout.fillWidth: true
                        indeterminate: Library.progress < 0
                        from: 0
                        to: 1
                        value: Library.progress
                    }

                    Controls.Label {
                        visible: Library.rate > 0
                        text: receivedText()
                    }
                }
            }

            FormCard.FormDelegateSeparator {
                visible: window.prompt !== null && window.prompt.kind !== "path"
            }

            FormCard.FormTextDelegate {
                visible: window.prompt !== null && window.prompt.kind !== "menu"
                text: window.promptTitle
                description: window.prompt !== null && window.prompt.kind === "disc" ? window.prompt.requires : ""
                textItem.wrapMode: Text.WordWrap
            }

            FormCard.FormComboBoxDelegate {
                id: menuBox
                visible: window.prompt !== null && window.prompt.kind === "menu"
                text: visible ? window.prompt.description : ""
                textRole: "label"
                valueRole: "value"
            }

            FormCard.FormButtonDelegate {
                visible: window.prompt !== null && window.prompt.kind === "menu"
                text: i18n("Continue")
                onClicked: Library.answerPrompt(menuBox.currentValue, true)
            }

            FormCard.FormButtonDelegate {
                visible: window.prompt !== null && window.prompt.kind === "disc"
                text: i18n("Autodetect")
                onClicked: Library.answerPrompt("", true)
            }

            FormCard.FormButtonDelegate {
                visible: window.prompt !== null && window.prompt.kind === "disc"
                text: i18n("Browse...")
                onClicked: discDialog.open()
            }

            FormCard.FormButtonDelegate {
                visible: window.prompt !== null && window.prompt.kind === "file"
                text: i18n("Select File")
                onClicked: promptFileDialog.open()
            }

            FormCard.FormDelegateSeparator {
                below: logSection.itemBelowPrev
            }

            FormCard.FormDelegateCollapsible {
                id: logSection
                text: expanded ? i18n("Show less") : i18n("Show more")

                Controls.ScrollView {
                    Layout.fillWidth: true
                    Layout.preferredHeight: Kirigami.Units.gridUnit * 14

                    Controls.TextArea {
                        readOnly: true
                        wrapMode: TextEdit.NoWrap
                        font.family: "monospace"
                        text: Library.log
                        onTextChanged: cursorPosition = length
                    }
                }
            }
        }
    }
}
