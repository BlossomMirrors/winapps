import QtQuick
import winapps
import org.kde.kirigamiaddons.formcard as FormCard

FormCard.AboutPage {
    id: page

    aboutData: ({
        displayName: i18n("WinApps"),
        productName: "winapps",
        componentName: Qt.application.name,
        shortDescription: i18n("Install and run Windows programs on Linux"),
        version: Qt.application.version,
        otherText: i18n("Runs Windows programs on Linux."),
        copyrightStatement: "© 2026 Blossom Labs",
        homepage: "https://blossom.computer",
        bugAddress: "https://dev.blossomos.org/blossom/arc-store/winapps/-/boards",
        desktopFileName: "org.blossomos.winapps",
        programLogo: "org.blossomos.winapps",
        authors: [],
        credits: [],
        translators: [],
        licenses: [{
            name: "GNU Affero General Public License v3.0 or later",
            text: LicenseText.text
        }]
    })

    donateUrl: "https://blossom.computer/donate"
    getInvolvedUrl: "https://dev.blossomos.org/blossom/arc-store/winapps"
    showLibraries: true
}
