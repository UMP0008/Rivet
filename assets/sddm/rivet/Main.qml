import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Rectangle {
    id: root
    width: 1920
    height: 1080
    color: "#000000"

    property int sessionIndex: sessionModel.lastIndex >= 0 ? sessionModel.lastIndex : 0
    property int userIndex: userModel.lastIndex >= 0 ? userModel.lastIndex : 0
    property string currentUser: userModel.data(userModel.index(userIndex, 0), Qt.UserRole + 1) || userModel.lastUser || "user"
    property string currentDisplayName: userModel.data(userModel.index(userIndex, 0), Qt.UserRole + 2) || currentUser
    property string errorText: ""
    property bool isVerifying: false
    property real enterOpacity: 0.0
    property real enterOffsetY: 22.0

    Component.onCompleted: {
        enterAnim.start()
        passwordInput.forceActiveFocus()
    }

    ParallelAnimation {
        id: enterAnim
        NumberAnimation {
            target: root; property: "enterOpacity"
            from: 0.0; to: 1.0; duration: 380; easing.type: Easing.OutQuart
        }
        NumberAnimation {
            target: root; property: "enterOffsetY"
            from: 22.0; to: 0.0; duration: 420; easing.type: Easing.OutQuart
        }
    }

    // 1. Full-bleed Wallpaper (matching Rivet's active wallpaper)
    Image {
        id: wallpaper
        anchors.fill: parent
        source: config.background ? config.background : "background.jpg"
        fillMode: Image.PreserveAspectCrop
        smooth: true
        asynchronous: false
        visible: status === Image.Ready
    }

    // Contrast scrim matching Rivet Lock Screen
    Rectangle {
        anchors.fill: parent
        gradient: Gradient {
            GradientStop { position: 0.0; color: "#58000000" }
            GradientStop { position: 0.45; color: "#32000000" }
            GradientStop { position: 1.0; color: "#96000000" }
        }
    }

    // Live 1Hz clock source
    Timer {
        interval: 1000
        running: true
        repeat: true
        triggeredOnStart: true
        onTriggered: {
            var now = new Date()
            clockText.text = Qt.formatTime(now, "HH:mm")
            dateText.text = Qt.formatDate(now, "dddd, MMMM d")
        }
    }

    // Subtle Top-Left Rivet Brand Mark (matching Lock Screen)
    Row {
        anchors.left: parent.left
        anchors.top: parent.top
        anchors.leftMargin: 24
        anchors.topMargin: 18
        spacing: 7
        opacity: root.enterOpacity

        Image {
            width: 22
            height: 22
            source: "rivet-logo.png"
            fillMode: Image.PreserveAspectFit
            smooth: true
            opacity: 0.86
            visible: status === Image.Ready
        }

        Text {
            anchors.verticalCenter: parent.verticalCenter
            text: "Rivet"
            font.family: config.fontFamily || "Inter"
            font.pixelSize: 13
            font.weight: Font.DemiBold
            color: "#b0f2f4fa"
        }
    }

    // 2. Monumental Centered Clock + Date
    Column {
        anchors.horizontalCenter: parent.horizontalCenter
        y: parent.height * 0.21 + root.enterOffsetY
        opacity: root.enterOpacity
        spacing: 6

        Text {
            id: clockText
            anchors.horizontalCenter: parent.horizontalCenter
            text: "00:00"
            font.family: config.displayFontFamily || "Inter Display"
            font.pixelSize: 136
            font.weight: Font.Black
            font.letterSpacing: -3.0
            color: "#f5f7fc"
            style: Text.Normal
        }

        Text {
            id: dateText
            anchors.horizontalCenter: parent.horizontalCenter
            text: ""
            font.family: config.fontFamily || "Inter"
            font.pixelSize: 20
            font.weight: Font.DemiBold
            color: "#e0f2f4fa"
        }
    }

    // 3. Bottom Account Identity Pill + Spring-Animated Password Capsule
    Column {
        id: authColumn
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.bottom: parent.bottom
        anchors.bottomMargin: 64 - root.enterOffsetY * 0.5
        opacity: root.enterOpacity
        spacing: 14

        // Account Info Pill (Avatar + Display Name + username@host)
        Rectangle {
            id: accountPill
            anchors.horizontalCenter: parent.horizontalCenter
            width: 264
            height: 56
            radius: 28
            color: "#b0000000"
            border.color: "#22ffffff"
            border.width: 1

            Row {
                anchors.fill: parent
                anchors.leftMargin: 10
                anchors.rightMargin: 14
                spacing: 12

                // Circular Avatar
                Rectangle {
                    id: avatarFrame
                    width: 38
                    height: 38
                    radius: 19
                    anchors.verticalCenter: parent.verticalCenter
                    color: "#26b8c6e0"
                    border.color: config.accentColor || "#b8c6e0"
                    border.width: 1.5
                    clip: true

                    Image {
                        id: avatarImg
                        anchors.fill: parent
                        anchors.margins: 1.5
                        source: config.avatar ? config.avatar : "avatar.png"
                        fillMode: Image.PreserveAspectCrop
                        smooth: true
                        visible: status === Image.Ready
                    }

                    Text {
                        anchors.centerIn: parent
                        visible: avatarImg.status !== Image.Ready
                        text: root.currentDisplayName.length > 0 ? root.currentDisplayName[0].toUpperCase() : "U"
                        font.family: config.fontFamily || "Inter"
                        font.pixelSize: 16
                        font.weight: Font.Bold
                        color: "#ffffff"
                    }
                }

                Column {
                    anchors.verticalCenter: parent.verticalCenter
                    spacing: 2

                    Text {
                        text: root.currentDisplayName
                        font.family: config.fontFamily || "Inter"
                        font.pixelSize: 13.5
                        font.weight: Font.DemiBold
                        color: "#f7f8fc"
                        elide: Text.ElideRight
                        width: 186
                    }

                    Text {
                        text: root.currentUser + "@" + sddm.hostName
                        font.family: config.fontFamily || "Inter"
                        font.pixelSize: 11
                        font.weight: Font.Medium
                        color: "#b0b6c4"
                        elide: Text.ElideRight
                        width: 186
                    }
                }
            }
        }

        // AMOLED Password Capsule
        Rectangle {
            id: passwordCapsule
            anchors.horizontalCenter: parent.horizontalCenter
            width: passwordInput.text.length > 0 || passwordInput.activeFocus ? 344 : 284
            height: 54
            radius: 27
            color: "#e6000000"
            border.width: 1.5
            border.color: root.errorText.length > 0
                ? "#ff453a"
                : (root.isVerifying ? (config.accentColor || "#b8c6e0") : (passwordInput.activeFocus ? "#48ffffff" : "#26ffffff"))

            Behavior on width {
                NumberAnimation { duration: 240; easing.type: Easing.OutBack; easing.overshoot: 0.6 }
            }
            Behavior on border.color {
                ColorAnimation { duration: 180 }
            }

            SequentialAnimation {
                id: shakeAnim
                NumberAnimation { target: passwordCapsule; property: "anchors.horizontalCenterOffset"; to: -12; duration: 50 }
                NumberAnimation { target: passwordCapsule; property: "anchors.horizontalCenterOffset"; to: 12; duration: 60 }
                NumberAnimation { target: passwordCapsule; property: "anchors.horizontalCenterOffset"; to: -8; duration: 55 }
                NumberAnimation { target: passwordCapsule; property: "anchors.horizontalCenterOffset"; to: 6; duration: 50 }
                NumberAnimation { target: passwordCapsule; property: "anchors.horizontalCenterOffset"; to: 0; duration: 50 }
            }

            TextInput {
                id: passwordInput
                anchors.left: parent.left
                anchors.right: submitBtn.left
                anchors.top: parent.top
                anchors.bottom: parent.bottom
                anchors.leftMargin: 22
                anchors.rightMargin: 8
                verticalAlignment: TextInput.AlignVCenter
                horizontalAlignment: TextInput.AlignHCenter
                echoMode: TextInput.Password
                passwordCharacter: "•"
                passwordMaskDelay: 0
                font.family: config.fontFamily || "Inter"
                font.pixelSize: 15
                color: "#ffffff"
                selectionColor: "#40ffffff"
                clip: true
                enabled: !root.isVerifying

                onTextChanged: {
                    if (text.length > 0 && root.errorText.length > 0) {
                        root.errorText = ""
                    }
                }

                Keys.onReturnPressed: doLogin()
                Keys.onEnterPressed: doLogin()

                Text {
                    anchors.centerIn: parent
                    text: root.isVerifying ? "Unlocking…" : "Enter password"
                    visible: passwordInput.text.length === 0
                    font.family: config.fontFamily || "Inter"
                    font.pixelSize: 13.5
                    font.weight: Font.Medium
                    color: "#8e94a4"
                }
            }

            Rectangle {
                id: submitBtn
                width: 34
                height: 34
                radius: 17
                anchors.right: parent.right
                anchors.rightMargin: 10
                anchors.verticalCenter: parent.verticalCenter
                color: submitMouse.containsMouse ? "#45ffffff" : "#22ffffff"
                opacity: passwordInput.text.length > 0 && !root.isVerifying ? 1.0 : 0.35

                Behavior on opacity { NumberAnimation { duration: 160 } }
                Behavior on color { ColorAnimation { duration: 140 } }

                Text {
                    anchors.centerIn: parent
                    text: "→"
                    font.family: config.fontFamily || "Inter"
                    font.pixelSize: 15
                    font.weight: Font.Bold
                    color: "#ffffff"
                }

                MouseArea {
                    id: submitMouse
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: doLogin()
                }
            }
        }

        // Error line
        Text {
            anchors.horizontalCenter: parent.horizontalCenter
            text: root.errorText
            visible: root.errorText.length > 0
            font.family: config.fontFamily || "Inter"
            font.pixelSize: 12.5
            font.weight: Font.DemiBold
            color: "#ff6961"
        }
    }

    // 4. Minimal Bottom-Left Session Switcher Pill
    Rectangle {
        anchors.left: parent.left
        anchors.bottom: parent.bottom
        anchors.leftMargin: 28
        anchors.bottomMargin: 24
        height: 34
        width: sessionLabel.implicitWidth + 28
        radius: 17
        color: sessionMouse.containsMouse ? "#c8000000" : "#88000000"
        border.color: "#20ffffff"
        border.width: 1
        opacity: root.enterOpacity

        Text {
            id: sessionLabel
            anchors.centerIn: parent
            text: sessionModel.data(sessionModel.index(root.sessionIndex, 0), Qt.DisplayRole) || "Hyprland"
            font.family: config.fontFamily || "Inter"
            font.pixelSize: 12
            font.weight: Font.Medium
            color: "#dce0ea"
        }

        MouseArea {
            id: sessionMouse
            anchors.fill: parent
            hoverEnabled: true
            cursorShape: Qt.PointingHandCursor
            onClicked: {
                if (sessionModel.rowCount() > 0) {
                    root.sessionIndex = (root.sessionIndex + 1) % sessionModel.rowCount()
                }
            }
        }
    }

    // 5. Minimal Bottom-Right Power Pill (Suspend · Reboot · Power Off)
    Row {
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        anchors.rightMargin: 28
        anchors.bottomMargin: 24
        spacing: 8
        opacity: root.enterOpacity

        Repeater {
            model: [
                { label: "Sleep", action: "suspend" },
                { label: "Reboot", action: "reboot" },
                { label: "Power Off", action: "poweroff" }
            ]

            Rectangle {
                height: 34
                width: pLabel.implicitWidth + 24
                radius: 17
                color: pMouse.containsMouse ? "#c8000000" : "#88000000"
                border.color: "#20ffffff"
                border.width: 1

                Text {
                    id: pLabel
                    anchors.centerIn: parent
                    text: modelData.label
                    font.family: config.fontFamily || "Inter"
                    font.pixelSize: 12
                    font.weight: Font.Medium
                    color: "#dce0ea"
                }

                MouseArea {
                    id: pMouse
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: {
                        if (modelData.action === "suspend") sddm.suspend()
                        else if (modelData.action === "reboot") sddm.reboot()
                        else if (modelData.action === "poweroff") sddm.powerOff()
                    }
                }
            }
        }
    }

    function doLogin() {
        if (root.isVerifying || passwordInput.text.length === 0) return
        root.isVerifying = true
        root.errorText = ""
        sddm.login(root.currentUser, passwordInput.text, root.sessionIndex)
    }

    Connections {
        target: sddm
        function onLoginFailed() {
            root.isVerifying = false
            root.errorText = "Incorrect password"
            passwordInput.text = ""
            shakeAnim.start()
            passwordInput.forceActiveFocus()
        }
        function onLoginSucceeded() {
            root.isVerifying = false
        }
    }
}
