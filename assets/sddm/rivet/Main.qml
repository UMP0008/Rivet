import QtQuick
import QtQuick.Controls
import QtQuick.Effects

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
    property real enterOffsetY: 16.0
    property string uiFont: config.fontFamily || "Inter"
    property string displayFont: config.displayFontFamily || "Inter Display"

    Component.onCompleted: {
        enterAnim.start()
        passwordInput.forceActiveFocus()
    }

    ParallelAnimation {
        id: enterAnim
        NumberAnimation {
            target: root
            property: "enterOpacity"
            from: 0.0
            to: 1.0
            duration: 360
            easing.type: Easing.OutQuart
        }
        NumberAnimation {
            target: root
            property: "enterOffsetY"
            from: 16.0
            to: 0.0
            duration: 400
            easing.type: Easing.OutQuart
        }
    }

    // 1. Pure, untouched full-bleed wallpaper + edge breath wrapped in bgLayer
    // so the liquid-glass shader refracts the exact rendered backdrop (matching brightness 1:1).
    Item {
        id: bgLayer
        anchors.fill: parent

        Image {
            id: wallpaper
            anchors.fill: parent
            source: config.background ? config.background : "background.jpg"
            fillMode: Image.PreserveAspectCrop
            smooth: true
            asynchronous: false
            visible: status === Image.Ready
        }

        // Whisper-light top & bottom edge breath only
        Rectangle {
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.top: parent.top
            height: parent.height * 0.25
            gradient: Gradient {
                GradientStop { position: 0.0; color: "#2e000000" }
                GradientStop { position: 1.0; color: "#00000000" }
            }
        }
        Rectangle {
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.bottom: parent.bottom
            height: parent.height * 0.28
            gradient: Gradient {
                GradientStop { position: 0.0; color: "#00000000" }
                GradientStop { position: 1.0; color: "#38000000" }
            }
        }
    }

    // Live 1Hz clock
    Timer {
        interval: 1000
        running: true
        repeat: true
        triggeredOnStart: true
        onTriggered: {
            var now = new Date()
            dateText.text = Qt.formatDate(now, "dddd, MMMM d")
            timeText.text = Qt.formatTime(now, "HH:mm")
        }
    }

    // 2. Quiet Top-Right macOS Menu-Bar Session & Power Controls
    Row {
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.rightMargin: 24
        anchors.topMargin: 16
        spacing: 16
        opacity: root.enterOpacity

        Text {
            text: sessionModel.data(sessionModel.index(root.sessionIndex, 0), Qt.DisplayRole) || "Hyprland"
            font.family: root.uiFont
            font.pixelSize: 13
            font.weight: Font.Medium
            color: sessionMouse.containsMouse ? "#ffffff" : "#ccffffff"
            Behavior on color { ColorAnimation { duration: 140 } }

            MouseArea {
                id: sessionMouse
                anchors.fill: parent
                anchors.margins: -5
                hoverEnabled: true
                cursorShape: Qt.PointingHandCursor
                onClicked: {
                    if (sessionModel.rowCount() > 0) {
                        root.sessionIndex = (root.sessionIndex + 1) % sessionModel.rowCount()
                    }
                }
            }
        }

        Repeater {
            model: [
                { label: "Sleep", action: "suspend" },
                { label: "Restart", action: "reboot" },
                { label: "Shut Down", action: "poweroff" }
            ]

            Text {
                text: modelData.label
                font.family: root.uiFont
                font.pixelSize: 13
                font.weight: Font.Medium
                color: pMouse.containsMouse ? "#ffffff" : "#a8ffffff"
                Behavior on color { ColorAnimation { duration: 140 } }

                MouseArea {
                    id: pMouse
                    anchors.fill: parent
                    anchors.margins: -5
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

    // 3. Upper-Center Apple macOS Date & Real GPU WWDC25 Clear 3D Liquid-Glass Clock
    Column {
        id: clockColumn
        anchors.horizontalCenter: parent.horizontalCenter
        y: Math.round(parent.height * 0.095 + root.enterOffsetY)
        spacing: 2
        opacity: root.enterOpacity

        Text {
            id: dateText
            anchors.horizontalCenter: parent.horizontalCenter
            text: ""
            font.family: root.displayFont
            font.pixelSize: 22
            font.weight: Font.DemiBold
            color: "#e6ffffff"
            style: Text.Normal
        }

        Item {
            id: clockSlot
            anchors.horizontalCenter: parent.horizontalCenter
            width: Math.max(timeText.implicitWidth, 64)
            height: Math.max(timeText.implicitHeight, 64)

            Item {
                id: clockContainer
                anchors.fill: parent
                anchors.margins: -32

                Item {
                    id: clockMaskItem
                    anchors.fill: parent

                    Text {
                        id: timeText
                        anchors.centerIn: parent
                        text: "00:00"
                        font.family: root.displayFont
                        font.pixelSize: 124
                        font.weight: Font.Bold
                        font.letterSpacing: -3.5
                        color: "#ffffff"
                    }
                }

                ShaderEffectSource {
                    id: clockMaskSource
                    anchors.fill: parent
                    sourceItem: clockMaskItem
                    hideSource: true
                    live: true
                    visible: false
                }

                ShaderEffectSource {
                    id: clockBgSource
                    property real bgPad: 48.0
                    width: clockContainer.width + bgPad * 2
                    height: clockContainer.height + bgPad * 2
                    sourceItem: bgLayer
                    sourceRect: Qt.rect(
                        clockColumn.x + clockSlot.x + clockContainer.x - bgPad,
                        clockColumn.y + clockSlot.y + clockContainer.y - bgPad,
                        clockContainer.width + bgPad * 2,
                        clockContainer.height + bgPad * 2
                    )
                    visible: false
                }

                ShaderEffect {
                    anchors.fill: parent
                    property variant maskTex: clockMaskSource
                    property variant bgTex: clockBgSource
                    property real bgPad: 48.0
                    property vector2d boxSize: Qt.vector2d(width, height)
                    fragmentShader: "clock_glass.frag.qsb"
                }
            }
        }
    }

    // 4. Bottom-Center Authentic Apple Auth Stack (Circular Avatar -> Name -> Compact Liquid-Glass Pill)
    Column {
        id: authColumn
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.bottom: parent.bottom
        anchors.bottomMargin: Math.round(46 - root.enterOffsetY * 0.5)
        spacing: 9
        opacity: root.enterOpacity

        // Circular User Avatar (true circular mask via MultiEffect)
        Item {
            id: avatarCircle
            anchors.horizontalCenter: parent.horizontalCenter
            width: 46
            height: 46

            Rectangle {
                id: avatarFallbackBg
                anchors.fill: parent
                radius: 23
                color: "#38ffffff"
                visible: avatarImg.status !== Image.Ready
            }

            Rectangle {
                id: avatarMask
                anchors.fill: parent
                radius: 23
                visible: false
                layer.enabled: true
            }

            Image {
                id: avatarImg
                anchors.fill: parent
                source: config.avatar ? config.avatar : "avatar.png"
                fillMode: Image.PreserveAspectCrop
                smooth: true
                visible: false
            }

            MultiEffect {
                anchors.fill: parent
                source: avatarImg
                maskEnabled: true
                maskSource: avatarMask
                visible: avatarImg.status === Image.Ready
            }

            Rectangle {
                anchors.fill: parent
                radius: 23
                color: "transparent"
                border.width: 1
                border.color: "#44ffffff"
            }

            Text {
                anchors.centerIn: parent
                visible: avatarImg.status !== Image.Ready
                text: root.currentDisplayName.length > 0 ? root.currentDisplayName[0].toUpperCase() : "U"
                font.family: root.uiFont
                font.pixelSize: 18
                font.weight: Font.DemiBold
                color: "#ffffff"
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

        // Display Name
        Text {
            anchors.horizontalCenter: parent.horizontalCenter
            text: root.currentDisplayName
            font.family: root.uiFont
            font.pixelSize: 15
            font.weight: Font.DemiBold
            color: "#f5ffffff"
        }

        // Compact WWDC25 Clear 3D Liquid-Glass Password Pill (real GPU SDF Snell's Law refraction)
        Item {
            id: pillContainer
            anchors.horizontalCenter: parent.horizontalCenter
            width: passwordInput.text.length > 0 ? 260 : 236
            height: 44

            Behavior on width {
                NumberAnimation { duration: 180; easing.type: Easing.OutCubic }
            }

            SequentialAnimation {
                id: shakeAnim
                NumberAnimation { target: pillContainer; property: "anchors.horizontalCenterOffset"; to: -10; duration: 45 }
                NumberAnimation { target: pillContainer; property: "anchors.horizontalCenterOffset"; to: 10; duration: 55 }
                NumberAnimation { target: pillContainer; property: "anchors.horizontalCenterOffset"; to: -6; duration: 50 }
                NumberAnimation { target: pillContainer; property: "anchors.horizontalCenterOffset"; to: 6; duration: 45 }
                NumberAnimation { target: pillContainer; property: "anchors.horizontalCenterOffset"; to: 0; duration: 45 }
            }

            ShaderEffectSource {
                id: pillBgSource
                property real pad: 64.0
                width: pillContainer.width + pad * 2
                height: pillContainer.height + pad * 2
                sourceItem: bgLayer
                sourceRect: Qt.rect(
                    authColumn.x + pillContainer.x - pad,
                    authColumn.y + pillContainer.y - pad,
                    pillContainer.width + pad * 2,
                    pillContainer.height + pad * 2
                )
                visible: false
            }

            ShaderEffect {
                anchors.fill: parent
                anchors.margins: -32
                property variant source: pillBgSource
                property real sourcePad: 64.0
                property vector2d boxSize: Qt.vector2d(pillContainer.width, pillContainer.height)
                property real shadowPad: 32.0
                property real radius: pillContainer.height * 0.5
                property real bevelWidth: 9.0
                property real maxThrow: 56.0
                property real volWidth: 20.0
                property real isError: root.errorText.length > 0 ? 1.0 : 0.0
                fragmentShader: "liquid_glass.frag.qsb"
            }

            TextInput {
                id: passwordInput
                anchors.left: parent.left
                anchors.right: submitBtn.left
                anchors.top: parent.top
                anchors.bottom: parent.bottom
                anchors.leftMargin: 14
                anchors.rightMargin: 6
                verticalAlignment: TextInput.AlignVCenter
                horizontalAlignment: TextInput.AlignLeft
                echoMode: TextInput.Password
                passwordCharacter: "•"
                passwordMaskDelay: 0
                font.family: root.uiFont
                font.pixelSize: 13
                font.letterSpacing: 2.0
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
                    anchors.left: parent.left
                    anchors.verticalCenter: parent.verticalCenter
                    anchors.verticalCenterOffset: 1
                    text: root.isVerifying ? "Unlocking…" : "Enter Password"
                    visible: passwordInput.text.length === 0
                    font.family: root.uiFont
                    font.pixelSize: 12
                    font.weight: Font.Medium
                    font.letterSpacing: 0.0
                    color: "#48000000"
                }

                Text {
                    anchors.left: parent.left
                    anchors.verticalCenter: parent.verticalCenter
                    text: root.isVerifying ? "Unlocking…" : "Enter Password"
                    visible: passwordInput.text.length === 0
                    font.family: root.uiFont
                    font.pixelSize: 12
                    font.weight: Font.Medium
                    font.letterSpacing: 0.0
                    color: "#d8ffffff"
                }
            }

            // Translucent circular submit arrow inside right edge
            Rectangle {
                id: submitBtn
                width: 24
                height: 24
                radius: 12
                anchors.right: parent.right
                anchors.rightMargin: 5
                anchors.verticalCenter: parent.verticalCenter
                color: submitMouse.containsMouse ? "#52ffffff" : "#38ffffff"
                border.width: 1
                border.color: "#70ffffff"
                opacity: passwordInput.text.length > 0 && !root.isVerifying ? 1.0 : 0.0
                Behavior on opacity { NumberAnimation { duration: 140 } }

                Text {
                    anchors.centerIn: parent
                    text: "→"
                    font.family: root.uiFont
                    font.pixelSize: 12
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

        // Quiet caption or error below pill
        Text {
            anchors.horizontalCenter: parent.horizontalCenter
            text: root.errorText.length > 0 ? root.errorText : "Enter Password"
            opacity: root.errorText.length > 0 || passwordInput.text.length > 0 ? 1.0 : 0.0
            font.family: root.uiFont
            font.pixelSize: 11
            font.weight: Font.Medium
            color: root.errorText.length > 0 ? "#ff7066" : "#96ffffff"
            Behavior on opacity { NumberAnimation { duration: 140 } }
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
