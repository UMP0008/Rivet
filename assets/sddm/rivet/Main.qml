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
    property real slideOffsetX: -24.0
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
            duration: 380
            easing.type: Easing.OutQuart
        }
        NumberAnimation {
            target: root
            property: "slideOffsetX"
            from: -24.0
            to: 0.0
            duration: 420
            easing.type: Easing.OutQuart
        }
    }

    // 1. Crisp, untouched full-bleed wallpaper (78% of screen stays pure artwork)
    Image {
        id: wallpaper
        anchors.fill: parent
        source: config.background ? config.background : "background.jpg"
        fillMode: Image.PreserveAspectCrop
        smooth: true
        asynchronous: false
        visible: status === Image.Ready
    }

    // Live 1Hz clock
    Timer {
        interval: 1000
        running: true
        repeat: true
        triggeredOnStart: true
        onTriggered: {
            var now = new Date()
            timeText.text = Qt.formatTime(now, "HH:mm")
            dateText.text = Qt.formatDate(now, "dddd, MMMM d")
        }
    }

    // 2. Floating 3D Liquid-Glass Monolith (1:1 with Rivet Lock Screen)
    Item {
        id: glassContainer
        x: 24 + root.slideOffsetX
        y: 24
        width: Math.min(364, Math.max(280, root.width - 48))
        height: Math.max(360, root.height - 48)
        opacity: root.enterOpacity

        // Layered 3D floating shadows behind the crystal sheet
        Rectangle {
            x: -5
            y: 16
            width: parent.width + 10
            height: parent.height + 4
            radius: 32
            color: "#22000000"
        }
        Rectangle {
            x: -1
            y: 7
            width: parent.width + 2
            height: parent.height + 1
            radius: 29
            color: "#30000000"
        }

        // Rounded mask for real GPU backdrop blur
        Rectangle {
            id: glassMask
            anchors.fill: parent
            radius: 28
            visible: false
            layer.enabled: true
        }

        // Real 3D liquid-glass refraction + GPU blur of the wallpaper behind the sheet
        Item {
            anchors.fill: parent
            layer.enabled: true
            layer.effect: MultiEffect {
                maskEnabled: true
                maskSource: glassMask
            }

            ShaderEffectSource {
                id: blurSource
                anchors.fill: parent
                sourceItem: wallpaper
                // Slight optical inset zoom (1.05x) for curved liquid-glass edge refraction
                sourceRect: Qt.rect(
                    glassContainer.x + glassContainer.width * 0.025,
                    glassContainer.y + glassContainer.height * 0.015,
                    glassContainer.width * 0.95,
                    glassContainer.height * 0.97
                )
                visible: false
            }

            MultiEffect {
                anchors.fill: parent
                source: blurSource
                blurEnabled: true
                blur: 1.0
                blurMax: 64
                saturation: 0.28
                brightness: 0.03
                autoPaddingEnabled: false
            }

            // Ultra-clear crystal dark gradient tint (lets rich wallpaper colors refract through)
            Rectangle {
                anchors.fill: parent
                gradient: Gradient {
                    GradientStop { position: 0.0; color: "#4a12141c" }
                    GradientStop { position: 0.55; color: "#600a0c12" }
                    GradientStop { position: 1.0; color: "#7207090e" }
                }
            }

            // Diagonal 3D liquid specular sheen across upper curved glass face
            Rectangle {
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.top: parent.top
                height: parent.height * 0.48
                gradient: Gradient {
                    GradientStop { position: 0.0; color: "#30ffffff" }
                    GradientStop { position: 0.30; color: "#10ffffff" }
                    GradientStop { position: 1.0; color: "#00ffffff" }
                }
            }

            // Bottom-right subtle internal caustic glow
            Rectangle {
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                width: parent.width * 0.85
                height: parent.height * 0.28
                gradient: Gradient {
                    GradientStop { position: 0.0; color: "#00ffffff" }
                    GradientStop { position: 1.0; color: "#18ffffff" }
                }
            }

            // Inner recessed thickness bevel (2px inside rim)
            Rectangle {
                anchors.fill: parent
                anchors.margins: 2
                radius: 26
                color: "transparent"
                border.width: 1
                border.color: "#26ffffff"
            }
        }

        // Outer 3D directional specular rim (crisp crystal edge)
        Rectangle {
            anchors.fill: parent
            radius: 28
            color: "transparent"
            border.width: 1
            border.color: "#52ffffff"
        }

        // Top: Quiet Date + Sculptural Calm Clock
        Column {
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.top: parent.top
            anchors.leftMargin: 30
            anchors.rightMargin: 30
            anchors.topMargin: 30
            spacing: 4

            Text {
                id: dateText
                text: ""
                font.family: root.uiFont
                font.pixelSize: 14
                font.weight: Font.Medium
                color: "#94ffffff"
            }

            Text {
                id: timeText
                x: -2
                text: "00:00"
                font.family: root.displayFont
                font.pixelSize: 82
                font.weight: Font.Light
                font.letterSpacing: -2.0
                color: "#fafbff"
            }
        }

        // Bottom: Avatar + Name + Tactile Frosted Password Capsule + Quiet Controls
        Column {
            id: bottomAuth
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.bottom: parent.bottom
            anchors.leftMargin: 30
            anchors.rightMargin: 30
            anchors.bottomMargin: 28
            spacing: 14

            // Clean Circular Avatar + Display Name (click to switch user if multiple exist)
            Row {
                width: parent.width
                spacing: 14

                Rectangle {
                    width: 40
                    height: 40
                    radius: 20
                    anchors.verticalCenter: parent.verticalCenter
                    color: "#24ffffff"
                    border.width: 1
                    border.color: "#2effffff"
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
                        font.pixelSize: 16
                        font.weight: Font.DemiBold
                        color: "#ffffff"
                    }
                }

                Text {
                    anchors.verticalCenter: parent.verticalCenter
                    text: root.currentDisplayName
                    font.family: root.uiFont
                    font.pixelSize: 18
                    font.weight: Font.DemiBold
                    color: "#fafbff"
                    elide: Text.ElideRight
                    width: bottomAuth.width - 56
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

            // Sculpted 3D Liquid-Glass Password Capsule
            Rectangle {
                id: passwordCapsule
                width: parent.width
                height: 44
                radius: 22
                gradient: Gradient {
                    GradientStop { position: 0.0; color: passwordInput.activeFocus ? "#30ffffff" : "#22ffffff" }
                    GradientStop { position: 0.5; color: passwordInput.activeFocus ? "#1effffff" : "#15ffffff" }
                    GradientStop { position: 1.0; color: passwordInput.activeFocus ? "#26ffffff" : "#1bffffff" }
                }
                border.width: 1
                border.color: root.errorText.length > 0
                    ? "#e0ff574f"
                    : (passwordInput.activeFocus ? "#66ffffff" : "#3cffffff")

                Behavior on border.color { ColorAnimation { duration: 150 } }

                SequentialAnimation {
                    id: shakeAnim
                    NumberAnimation { target: passwordCapsule; property: "x"; to: -10; duration: 45 }
                    NumberAnimation { target: passwordCapsule; property: "x"; to: 10; duration: 55 }
                    NumberAnimation { target: passwordCapsule; property: "x"; to: -6; duration: 50 }
                    NumberAnimation { target: passwordCapsule; property: "x"; to: 6; duration: 45 }
                    NumberAnimation { target: passwordCapsule; property: "x"; to: 0; duration: 45 }
                }

                TextInput {
                    id: passwordInput
                    anchors.left: parent.left
                    anchors.right: submitBtn.left
                    anchors.top: parent.top
                    anchors.bottom: parent.bottom
                    anchors.leftMargin: 18
                    anchors.rightMargin: 8
                    verticalAlignment: TextInput.AlignVCenter
                    horizontalAlignment: TextInput.AlignLeft
                    echoMode: TextInput.Password
                    passwordCharacter: "•"
                    passwordMaskDelay: 0
                    font.family: root.uiFont
                    font.pixelSize: 15
                    font.letterSpacing: 2.5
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
                        text: root.isVerifying ? "Unlocking…" : "Enter password"
                        visible: passwordInput.text.length === 0
                        font.family: root.uiFont
                        font.pixelSize: 13
                        font.weight: Font.Normal
                        font.letterSpacing: 0.0
                        color: "#70ffffff"
                    }
                }

                // Crisp solid white circular submit button inside right edge
                Rectangle {
                    id: submitBtn
                    width: 32
                    height: 32
                    radius: 16
                    anchors.right: parent.right
                    anchors.rightMargin: 6
                    anchors.verticalCenter: parent.verticalCenter
                    color: submitMouse.containsMouse ? "#e0e0e4" : "#f7f7fa"
                    opacity: passwordInput.text.length > 0 && !root.isVerifying ? 1.0 : 0.0
                    Behavior on opacity { NumberAnimation { duration: 140 } }

                    Text {
                        anchors.centerIn: parent
                        text: "→"
                        font.family: root.uiFont
                        font.pixelSize: 14
                        font.weight: Font.Bold
                        color: "#0a0a0d"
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

            // Error text
            Text {
                text: root.errorText
                visible: root.errorText.length > 0
                font.family: root.uiFont
                font.pixelSize: 12
                font.weight: Font.Medium
                color: "#ff7066"
            }

            // Quiet monochrome session & power row
            Row {
                width: parent.width
                spacing: 14
                topPadding: 4

                Text {
                    text: sessionModel.data(sessionModel.index(root.sessionIndex, 0), Qt.DisplayRole) || "Hyprland"
                    font.family: root.uiFont
                    font.pixelSize: 12
                    font.weight: Font.Medium
                    color: sessionMouse.containsMouse ? "#e8ffffff" : "#78ffffff"
                    Behavior on color { ColorAnimation { duration: 140 } }

                    MouseArea {
                        id: sessionMouse
                        anchors.fill: parent
                        anchors.margins: -4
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
                    text: "·"
                    font.family: root.uiFont
                    font.pixelSize: 12
                    color: "#38ffffff"
                }

                Repeater {
                    model: [
                        { label: "Sleep", action: "suspend" },
                        { label: "Restart", action: "reboot" },
                        { label: "Off", action: "poweroff" }
                    ]

                    Text {
                        text: modelData.label
                        font.family: root.uiFont
                        font.pixelSize: 12
                        font.weight: Font.Medium
                        color: pMouse.containsMouse
                            ? (modelData.action === "poweroff" ? "#ff5e57" : "#e8ffffff")
                            : "#68ffffff"
                        Behavior on color { ColorAnimation { duration: 140 } }

                        MouseArea {
                            id: pMouse
                            anchors.fill: parent
                            anchors.margins: -4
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
