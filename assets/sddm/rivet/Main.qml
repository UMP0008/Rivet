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
    property real enterOffsetY: 18.0
    property real marginX: Math.max(40, Math.min(84, width * 0.045))
    property real bottomMargin: Math.max(56, Math.min(88, height * 0.075))
    property color accentColor: config.accentColor ? config.accentColor : "#c8d0dc"
    property string uiFont: config.fontFamily || "Inter"
    property string displayFont: config.displayFontFamily || "Inter Display"

    Component.onCompleted: {
        enterAnim.start()
        passwordInput.forceActiveFocus()
    }

    ParallelAnimation {
        id: enterAnim
        NumberAnimation {
            target: root; property: "enterOpacity"
            from: 0.0; to: 1.0; duration: 360; easing.type: Easing.OutQuart
        }
        NumberAnimation {
            target: root; property: "enterOffsetY"
            from: 18.0; to: 0.0; duration: 420; easing.type: Easing.OutQuart
        }
    }

    // 1. Full-bleed Wallpaper
    Image {
        id: wallpaper
        anchors.fill: parent
        source: config.background ? config.background : "background.jpg"
        fillMode: Image.PreserveAspectCrop
        smooth: true
        asynchronous: false
        visible: status === Image.Ready
    }

    // Directional editorial bottom-up scrim (keeps upper wallpaper crisp)
    Rectangle {
        anchors.fill: parent
        gradient: Gradient {
            GradientStop { position: 0.0; color: "#28000000" }
            GradientStop { position: 0.42; color: "#14000000" }
            GradientStop { position: 0.72; color: "#5c000000" }
            GradientStop { position: 1.0; color: "#c4000000" }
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
            hourText.text = Qt.formatTime(now, "HH")
            minText.text = Qt.formatTime(now, "mm")
            headerDateText.text = Qt.formatDate(now, "ddd · d MMM").toUpperCase()
        }
    }

    // 2. Top Bare Architectural Header (Zero pill boxes)
    Row {
        anchors.left: parent.left
        anchors.top: parent.top
        anchors.leftMargin: root.marginX
        anchors.topMargin: 26
        spacing: 8
        opacity: root.enterOpacity

        Image {
            width: 18
            height: 18
            anchors.verticalCenter: parent.verticalCenter
            source: "rivet-logo.png"
            fillMode: Image.PreserveAspectFit
            smooth: true
            opacity: 0.78
            visible: status === Image.Ready
        }

        Text {
            anchors.verticalCenter: parent.verticalCenter
            text: "RIVET"
            font.family: root.uiFont
            font.pixelSize: 12
            font.weight: Font.DemiBold
            font.letterSpacing: 1.4
            color: "#a8ffffff"
        }

        Text {
            anchors.verticalCenter: parent.verticalCenter
            text: "·"
            font.family: root.uiFont
            font.pixelSize: 12
            color: "#55ffffff"
        }

        Text {
            id: headerDateText
            anchors.verticalCenter: parent.verticalCenter
            text: ""
            font.family: root.uiFont
            font.pixelSize: 12
            font.weight: Font.Medium
            font.letterSpacing: 0.8
            color: "#8fffffff"
        }
    }

    // Top-right bare typographic Session & Power controls (no boxed pills)
    Row {
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.rightMargin: root.marginX
        anchors.topMargin: 28
        spacing: 18
        opacity: root.enterOpacity

        // Session switcher
        Text {
            id: sessionLabel
            text: (sessionModel.data(sessionModel.index(root.sessionIndex, 0), Qt.DisplayRole) || "Hyprland").toUpperCase()
            font.family: root.uiFont
            font.pixelSize: 11.5
            font.weight: Font.Medium
            font.letterSpacing: 0.9
            color: sessionMouse.containsMouse ? "#ffffff" : "#9cffffff"
            Behavior on color { ColorAnimation { duration: 140 } }

            MouseArea {
                id: sessionMouse
                anchors.fill: parent
                anchors.margins: -6
                hoverEnabled: true
                cursorShape: Qt.PointingHandCursor
                onClicked: {
                    if (sessionModel.rowCount() > 0) {
                        root.sessionIndex = (root.sessionIndex + 1) % sessionModel.rowCount()
                    }
                }
            }
        }

        Text {
            text: "|"
            font.family: root.uiFont
            font.pixelSize: 11.5
            color: "#38ffffff"
        }

        Repeater {
            model: [
                { label: "SLEEP", action: "suspend" },
                { label: "RESTART", action: "reboot" },
                { label: "SHUT DOWN", action: "poweroff" }
            ]

            Text {
                text: modelData.label
                font.family: root.uiFont
                font.pixelSize: 11.5
                font.weight: Font.Medium
                font.letterSpacing: 0.9
                color: pMouse.containsMouse
                    ? (modelData.action === "poweroff" ? "#ff5e57" : "#ffffff")
                    : "#80ffffff"
                Behavior on color { ColorAnimation { duration: 140 } }

                MouseArea {
                    id: pMouse
                    anchors.fill: parent
                    anchors.margins: -6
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

    // 3. Lower-Left Monumental Stacked Editorial Clock (matches Rivet Lock Screen 1:1)
    Item {
        id: clockBlock
        anchors.left: parent.left
        anchors.bottom: parent.bottom
        anchors.leftMargin: root.marginX
        anchors.bottomMargin: root.bottomMargin - root.enterOffsetY
        width: 260
        height: 248
        opacity: root.enterOpacity

        // Razor-thin vertical architectural hairline
        Rectangle {
            x: 0
            y: 14
            width: 2.5
            height: parent.height - 24
            radius: 1.25
            color: root.accentColor
            opacity: 0.85
        }

        Text {
            id: hourText
            x: 20
            y: -8
            text: "00"
            font.family: root.displayFont
            font.pixelSize: 126
            font.weight: Font.Bold
            font.letterSpacing: -4.0
            color: "#fafbff"
        }

        Text {
            id: minText
            x: 20
            y: 112
            text: "00"
            font.family: root.displayFont
            font.pixelSize: 126
            font.weight: Font.Light
            font.letterSpacing: -4.0
            color: "#b0fafbff"
        }
    }

    // 4. Lower-Right Minimal Auth Anchor (Zero black pill boxes — bare identity + precision hairline)
    Item {
        id: authBlock
        width: Math.min(340, Math.max(260, root.width * 0.34))
        height: 124
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        anchors.rightMargin: root.marginX
        anchors.bottomMargin: root.bottomMargin - root.enterOffsetY * 0.6
        opacity: root.enterOpacity

        // Bare editorial identity row (click to cycle users when multiple exist)
        Row {
            id: userRow
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.top: parent.top
            spacing: 14

            Rectangle {
                width: 38
                height: 38
                radius: 19
                anchors.verticalCenter: parent.verticalCenter
                color: "#22ffffff"
                border.color: "#38ffffff"
                border.width: 1
                clip: true

                Image {
                    id: avatarImg
                    anchors.fill: parent
                    anchors.margins: 1
                    source: config.avatar ? config.avatar : "avatar.png"
                    fillMode: Image.PreserveAspectCrop
                    smooth: true
                    visible: status === Image.Ready
                }

                Text {
                    anchors.centerIn: parent
                    visible: avatarImg.status !== Image.Ready
                    text: root.currentDisplayName.length > 0 ? root.currentDisplayName[0].toUpperCase() : "U"
                    font.family: root.uiFont
                    font.pixelSize: 15
                    font.weight: Font.Bold
                    color: "#ffffff"
                }
            }

            Column {
                anchors.verticalCenter: parent.verticalCenter
                spacing: 2

                Text {
                    text: root.currentDisplayName
                    font.family: root.uiFont
                    font.pixelSize: 16
                    font.weight: Font.DemiBold
                    color: "#fafbff"
                    elide: Text.ElideRight
                    width: authBlock.width - 54
                }

                Text {
                    text: root.currentUser + "@" + sddm.hostName
                    font.family: root.uiFont
                    font.pixelSize: 11.5
                    font.weight: Font.Normal
                    color: "#7affffff"
                    elide: Text.ElideRight
                    width: authBlock.width - 54
                }
            }

            MouseArea {
                anchors.fill: parent
                enabled: userModel.rowCount() > 1
                cursorShape: userModel.rowCount() > 1 ? Qt.PointingHandCursor : Qt.ArrowCursor
                onClicked: {
                    if (userModel.rowCount() > 1) {
                        root.userIndex = (root.userIndex + 1) % userModel.rowCount()
                        passwordInput.forceActiveFocus()
                    }
                }
            }
        }

        // Precision Hairline Password Input
        Item {
            id: passwordField
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.bottom: parent.bottom
            anchors.bottomMargin: 22
            height: 38

            SequentialAnimation {
                id: shakeAnim
                NumberAnimation { target: passwordField; property: "anchors.leftMargin"; to: -10; duration: 45 }
                NumberAnimation { target: passwordField; property: "anchors.leftMargin"; to: 10; duration: 55 }
                NumberAnimation { target: passwordField; property: "anchors.leftMargin"; to: -6; duration: 50 }
                NumberAnimation { target: passwordField; property: "anchors.leftMargin"; to: 6; duration: 45 }
                NumberAnimation { target: passwordField; property: "anchors.leftMargin"; to: 0; duration: 45 }
            }

            TextInput {
                id: passwordInput
                anchors.left: parent.left
                anchors.right: submitBtn.left
                anchors.top: parent.top
                anchors.bottom: hairline.top
                anchors.rightMargin: 8
                verticalAlignment: TextInput.AlignVCenter
                horizontalAlignment: TextInput.AlignLeft
                echoMode: TextInput.Password
                passwordCharacter: "•"
                passwordMaskDelay: 0
                font.family: root.uiFont
                font.pixelSize: 16
                font.letterSpacing: 3.0
                color: "#fafbff"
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
                    anchors.left: parent.left
                    anchors.verticalCenter: parent.verticalCenter
                    text: root.isVerifying ? "Verifying…" : "Enter password"
                    visible: passwordInput.text.length === 0
                    font.family: root.uiFont
                    font.pixelSize: 13.5
                    font.weight: Font.Medium
                    font.letterSpacing: 0.0
                    color: "#70ffffff"
                }
            }

            // Minimal bare submit arrow
            Text {
                id: submitBtn
                anchors.right: parent.right
                anchors.verticalCenter: passwordInput.verticalCenter
                text: "→"
                font.family: root.uiFont
                font.pixelSize: 17
                font.weight: Font.DemiBold
                color: submitMouse.containsMouse ? "#ffffff" : "#d8ffffff"
                opacity: passwordInput.text.length > 0 && !root.isVerifying ? 1.0 : 0.0
                Behavior on opacity { NumberAnimation { duration: 150 } }

                MouseArea {
                    id: submitMouse
                    anchors.fill: parent
                    anchors.margins: -8
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: doLogin()
                }
            }

            // Baseline hairline
            Rectangle {
                id: hairline
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                height: 1.5
                color: root.errorText.length > 0
                    ? "#ff453a"
                    : (passwordInput.activeFocus ? "#58ffffff" : "#30ffffff")
                Behavior on color { ColorAnimation { duration: 160 } }

                // Progress fill along hairline as characters are typed
                Rectangle {
                    anchors.left: parent.left
                    anchors.verticalCenter: parent.verticalCenter
                    height: 2.0
                    width: root.isVerifying
                        ? parent.width * 0.35
                        : Math.min(parent.width, parent.width * (passwordInput.text.length / 12.0))
                    color: "#fafbff"
                    visible: passwordInput.text.length > 0 || root.isVerifying
                    Behavior on width { NumberAnimation { duration: 140; easing.type: Easing.OutCubic } }
                }
            }
        }

        // Error line cleanly below the hairline
        Text {
            anchors.left: parent.left
            anchors.bottom: parent.bottom
            text: root.errorText
            visible: root.errorText.length > 0
            font.family: root.uiFont
            font.pixelSize: 12
            font.weight: Font.Medium
            color: "#ff6961"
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
