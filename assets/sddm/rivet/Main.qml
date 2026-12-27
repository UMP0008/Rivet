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

    // 1. Pure, untouched full-bleed wallpaper (Apple macOS clarity)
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
            GradientStop { position: 0.0; color: "#3a000000" }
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
            GradientStop { position: 1.0; color: "#58000000" }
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

    // 3. Upper-Center Apple macOS Date & Translucent Clock
    Column {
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

        // 3D Clear Liquid-Glass Clock Numerals (subtle floating depth shadow + crystal edge)
        Text {
            id: timeText
            anchors.horizontalCenter: parent.horizontalCenter
            text: "00:00"
            font.family: root.displayFont
            font.pixelSize: 124
            font.weight: Font.Bold
            font.letterSpacing: -3.5
            color: "#88ffffff"
            style: Text.Outline
            styleColor: "#ccffffff"
            layer.enabled: true
            layer.effect: MultiEffect {
                shadowEnabled: true
                shadowColor: "#48000000"
                shadowBlur: 0.45
                shadowVerticalOffset: 6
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

        // Circular User Avatar (click to switch user if multiple exist)
        Rectangle {
            id: avatarCircle
            anchors.horizontalCenter: parent.horizontalCenter
            width: 46
            height: 46
            radius: 23
            color: "#38ffffff"
            border.width: 1
            border.color: "#5cffffff"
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

        // Compact Apple Liquid-Glass Password Pill (real GPU blur of pixels behind pill)
        Item {
            id: pillContainer
            anchors.horizontalCenter: parent.horizontalCenter
            width: passwordInput.text.length > 0 ? 222 : 198
            height: 34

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

            // Layered 3D floating shadows behind the crystal pill
            Rectangle {
                x: -3
                y: 8
                width: parent.width + 6
                height: parent.height + 2
                radius: 20
                color: "#22000000"
            }
            Rectangle {
                x: -1
                y: 3
                width: parent.width + 2
                height: parent.height
                radius: 18
                color: "#30000000"
            }

            Rectangle {
                id: pillMask
                anchors.fill: parent
                radius: 17
                visible: false
                layer.enabled: true
            }

            // Clear 3D Liquid Glass (gentle optical lens refraction, zero milky fog)
            Item {
                anchors.fill: parent
                layer.enabled: true
                layer.effect: MultiEffect {
                    maskEnabled: true
                    maskSource: pillMask
                }

                ShaderEffectSource {
                    id: pillBlurSrc
                    anchors.fill: parent
                    sourceItem: wallpaper
                    sourceRect: Qt.rect(
                        authColumn.x + pillContainer.x + pillContainer.width * 0.06,
                        authColumn.y + pillContainer.y + pillContainer.height * 0.08,
                        pillContainer.width * 0.88,
                        pillContainer.height * 0.84
                    )
                    visible: false
                }

                MultiEffect {
                    anchors.fill: parent
                    source: pillBlurSrc
                    blurEnabled: true
                    blur: 0.28
                    blurMax: 18
                    saturation: 0.35
                    brightness: 0.04
                    autoPaddingEnabled: false
                }

                // Ultra-clear subtle contrast veil (no opaque white milk)
                Rectangle {
                    anchors.fill: parent
                    color: "#240a0c14"
                }

                // 3D curved top meniscus specular glare
                Rectangle {
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.top: parent.top
                    height: parent.height * 0.52
                    gradient: Gradient {
                        GradientStop { position: 0.0; color: "#54ffffff" }
                        GradientStop { position: 0.45; color: "#14ffffff" }
                        GradientStop { position: 1.0; color: "#00ffffff" }
                    }
                }

                // Bottom internal caustic reflection
                Rectangle {
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.bottom: parent.bottom
                    height: parent.height * 0.34
                    gradient: Gradient {
                        GradientStop { position: 0.0; color: "#00ffffff" }
                        GradientStop { position: 1.0; color: "#2cffffff" }
                    }
                }

                // Inner recessed chromatic/refraction thickness groove
                Rectangle {
                    anchors.fill: parent
                    anchors.margins: 2
                    radius: 15
                    color: "transparent"
                    border.width: 1
                    border.color: "#38dcf2ff"
                }
            }

            // Outer razor-sharp 3D specular crystal rim
            Rectangle {
                anchors.fill: parent
                radius: 17
                color: "transparent"
                border.width: 1
                border.color: root.errorText.length > 0 ? "#ebff574f" : "#b8ffffff"
                Behavior on border.color { ColorAnimation { duration: 140 } }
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
                    text: root.isVerifying ? "Unlocking…" : "Enter Password"
                    visible: passwordInput.text.length === 0
                    font.family: root.uiFont
                    font.pixelSize: 12
                    font.weight: Font.Medium
                    font.letterSpacing: 0.0
                    color: "#a8ffffff"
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
