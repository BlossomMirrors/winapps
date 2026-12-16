import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import winapps
import org.kde.kirigami as Kirigami
import org.kde.kirigamiaddons.formcard as FormCard

FormCard.FormCardPage {
    id: page

    title: i18n("Debugging")

    FormCard.FormHeader {
        title: i18n("Logging")
    }

    FormCard.FormCard {
        FormCard.FormComboBoxDelegate {
            text: "UMU_LOG"
            description: i18n("How much detail goes into the log. debug also logs what the compatibility tool does.")
            model: ["", "1", "debug", "warn"]
            currentIndex: model.indexOf(Library.umuLog)
            onCurrentValueChanged: Library.umuLog = currentValue
        }

        FormCard.FormDelegateSeparator { }

        FormCard.FormComboBoxDelegate {
            text: "PROTON_VERB"
            description: i18n("How the program is started.")
            model: ["waitforexitandrun", "run", "runinprefix", "getcompatpath", "getnativepath"]
            currentIndex: model.indexOf(Library.protonVerb)
            onCurrentValueChanged: Library.protonVerb = currentValue
        }
    }

    FormCard.FormHeader {
        title: i18n("Steam runtime")
    }

    FormCard.FormCard {
        FormCard.FormTextFieldDelegate {
            label: "PROTONPATH"
            placeholderText: Library.defaultProton()
            description: i18n("Leave empty to use the version shown above.")
            text: Library.protonPath
            onTextChanged: Library.protonPath = text
        }

        FormCard.FormDelegateSeparator { }

        FormCard.FormSwitchDelegate {
            text: "UMU_NO_RUNTIME"
            description: i18n("Start programs without the Steam runtime.")
            checked: Library.noRuntime
            onToggled: Library.noRuntime = checked
        }

        FormCard.FormDelegateSeparator { }

        FormCard.FormSwitchDelegate {
            text: "UMU_RUNTIME_UPDATE=0"
            description: i18n("Don't look for updates to the Steam runtime when a program starts.")
            checked: Library.skipRuntimeUpdate
            onToggled: Library.skipRuntimeUpdate = checked
        }

        FormCard.FormDelegateSeparator { }

        FormCard.FormSwitchDelegate {
            text: "UMU_NO_PROTON"
            description: i18n("For Linux programs: use the Steam runtime without Windows support.")
            checked: Library.noProton
            onToggled: Library.noProton = checked
        }
    }

    FormCard.FormHeader {
        title: i18n("Settings for the next start")
    }

    FormCard.FormCard {
        FormCard.FormTextDelegate {
            Layout.fillWidth: true
            textItem.wrapMode: Text.WordWrap
            text: Library.envPreview()
            description: i18n("The values in angle brackets are filled in for each app.")
        }
    }

    FormCard.FormHeader {
        title: i18n("Output")

        actions: [
            Kirigami.Action {
                icon.name: "edit-clear-all-symbolic"
                text: i18n("Clear")
                onTriggered: Library.clearLog()
            }
        ]
    }

    FormCard.FormCard {
        Controls.ScrollView {
            Layout.fillWidth: true
            Layout.preferredHeight: Kirigami.Units.gridUnit * 18

            Controls.TextArea {
                id: logView
                readOnly: true
                wrapMode: TextEdit.NoWrap
                font.family: "monospace"
                text: Library.log
                onTextChanged: cursorPosition = length
            }
        }
    }
}
