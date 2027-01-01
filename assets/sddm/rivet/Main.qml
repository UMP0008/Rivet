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
    property real enterOffsetY: 14.0
    property real clockScale: 0.96
    property real authOpacity: 0.0
    property real authOffsetY: 18.0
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
            duration: 420
            easing.type: Easing.OutQuart
        }
        NumberAnimation {
            target: root
            property: "enterOffsetY"
            from: 14.0
            to: 0.0
            duration: 460
            easing.type: Easing.OutQuart
        }
        NumberAnimation {
            target: root
            property: "clockScale"
            from: 0.96
            to: 1.0
            duration: 480
            easing.type: Easing.OutBack
            easing.overshoot: 1.1
        }
        SequentialAnimation {
            PauseAnimation { duration: 75 }
            ParallelAnimation {
                NumberAnimation {
                    target: root
                    property: "authOpacity"
                    from: 0.0
                    to: 1.0
                    duration: 380
                    easing.type: Easing.OutQuart
                }
                NumberAnimation {
                    target: root
                    property: "authOffsetY"
                    from: 18.0
                    to: 0.0
                    duration: 440
                    easing.type: Easing.OutBack
                    easing.overshoot: 1.15
                }
            }
        }
    }

    // 1. Full-bleed mipmapped wallpaper wrapped in bgLayer so GPU liquid glass refracts 1:1
    Item {
        id: bgLayer
        anchors.fill: parent

        Image {
            id: wallpaper
            anchors.fill: parent
            source: config.background ? config.background : "background.jpg"
            fillMode: Image.PreserveAspectCrop
            smooth: true
            mipmap: true
            asynchronous: false
            visible: status === Image.Ready
        }

        // Whisper-light top & bottom vignette for contrast without dulling the wallpaper
        Rectangle {
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.top: parent.top
            height: parent.height * 0.24
            gradient: Gradient {
                GradientStop { position: 0.0; color: "#2c000000" }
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
                GradientStop { position: 1.0; color: "#36000000" }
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

    // 2. Top-Right Minimal Liquid-Glass Control Pill (Session + Sleep / Restart / Shut Down)
    Item {
        id: topBarPill
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.rightMargin: 24
        anchors.topMargin: 18
        width: topBarRow.implicitWidth + 28
        height: 34
        opacity: root.enterOpacity

        ShaderEffectSource {
            id: topBarBgSource
            property real pad: 48.0
            width: topBarPill.width + pad * 2
            height: topBarPill.height + pad * 2
            smooth: true
            sourceItem: bgLayer
            sourceRect: Qt.rect(
                topBarPill.x - pad,
                topBarPill.y - pad,
                topBarPill.width + pad * 2,
                topBarPill.height + pad * 2
            )
            visible: false
        }

        ShaderEffect {
            anchors.fill: parent
            anchors.margins: -24
            smooth: true
            property variant source: topBarBgSource
            property real sourcePad: 48.0
            property vector2d boxSize: Qt.vector2d(topBarPill.width, topBarPill.height)
            property real shadowPad: 24.0
            property real radius: topBarPill.height * 0.5
            property real bevelWidth: 11.0
            property real maxThrow: 42.0
            property real volWidth: 16.0
            property real isError: 0.0
            fragmentShader: "liquid_glass.frag.qsb"
        }

        Row {
            id: topBarRow
            anchors.centerIn: parent
            spacing: 14

            Text {
                text: sessionModel.data(sessionModel.index(root.sessionIndex, 0), Qt.DisplayRole) || "Hyprland"
                font.family: root.uiFont
                font.pixelSize: 12
                font.weight: Font.DemiBold
                renderType: Text.NativeRendering
                color: sessionMouse.containsMouse ? "#ffffff" : "#dcffffff"
                Behavior on color { ColorAnimation { duration: 130 } }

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

            Rectangle {
                width: 1
                height: 12
                anchors.verticalCenter: parent.verticalCenter
                color: "#2effffff"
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
                    font.pixelSize: 12
                    font.weight: Font.Medium
                    renderType: Text.NativeRendering
                    color: pMouse.containsMouse ? "#ffffff" : "#b8ffffff"
                    Behavior on color { ColorAnimation { duration: 130 } }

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
    }

    // 3. Upper-Center Date & Retina-Supersampled GPU Snell's Law Liquid-Glass Clock
    Column {
        id: clockColumn
        anchors.horizontalCenter: parent.horizontalCenter
        y: Math.round(parent.height * 0.095 + root.enterOffsetY)
        spacing: 0
        opacity: root.enterOpacity
        scale: root.clockScale

        Text {
            id: dateText
            anchors.horizontalCenter: parent.horizontalCenter
            text: ""
            font.family: root.displayFont
            font.pixelSize: 22
            font.weight: Font.DemiBold
            renderType: Text.NativeRendering
            color: "#ebffffff"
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
                        font.pixelSize: 132
                        font.weight: Font.Bold
                        font.letterSpacing: -3.8
                        renderType: Text.NativeRendering
                        color: "#ffffff"
                    }
                }

                // 2x supersampled glyph mask eliminates blurriness & banding in the refraction shader
                ShaderEffectSource {
                    id: clockMaskSource
                    anchors.fill: parent
                    sourceItem: clockMaskItem
                    textureSize: Qt.size(Math.max(2, Math.round(width * 2)), Math.max(2, Math.round(height * 2)))
                    smooth: true
                    hideSource: true
                    live: true
                    visible: false
                }

                ShaderEffectSource {
                    id: clockBgSource
                    property real bgPad: 48.0
                    width: clockContainer.width + bgPad * 2
                    height: clockContainer.height + bgPad * 2
                    smooth: true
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
                    smooth: true
                    property variant maskTex: clockMaskSource
                    property variant bgTex: clockBgSource
                    property real bgPad: 48.0
                    property vector2d boxSize: Qt.vector2d(width, height)
                    fragmentShader: "clock_glass.frag.qsb"
                }
            }
        }
    }

    // 4. Bottom-Center Auth Stack (Mipmapped Circular Avatar -> Name -> Borderless Liquid-Glass Pill)
    Column {
        id: authColumn
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.bottom: parent.bottom
        anchors.bottomMargin: Math.round(48 - root.authOffsetY)
        spacing: 10
        opacity: root.authOpacity

        // Crisp Mipmapped Circular Avatar (no painted white ring, subtle elevation shadow)
        Item {
            id: avatarCircle
            anchors.horizontalCenter: parent.horizontalCenter
            width: 54
            height: 54

            Rectangle {
                id: avatarFallbackBg
                anchors.fill: parent
                radius: 27
                color: "#38ffffff"
                visible: avatarImg.status !== Image.Ready
            }

            Rectangle {
                id: avatarMask
                anchors.fill: parent
                radius: 27
                visible: false
                layer.enabled: true
                layer.smooth: true
                layer.samples: 4
            }

            Image {
                id: avatarImg
                anchors.fill: parent
                source: config.avatar ? config.avatar : "avatar.png"
                sourceSize: Qt.size(216, 216)
                fillMode: Image.PreserveAspectCrop
                smooth: true
                mipmap: true
                visible: false
            }

            MultiEffect {
                anchors.fill: parent
                source: avatarImg
                maskEnabled: true
                maskSource: avatarMask
                shadowEnabled: true
                shadowBlur: 0.45
                shadowVerticalOffset: 4
                shadowColor: "#55000000"
                visible: avatarImg.status === Image.Ready
            }

            Text {
                anchors.centerIn: parent
                visible: avatarImg.status !== Image.Ready
                text: root.currentDisplayName.length > 0 ? root.currentDisplayName[0].toUpperCase() : "U"
                font.family: root.uiFont
                font.pixelSize: 20
                font.weight: Font.DemiBold
                renderType: Text.NativeRendering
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
            renderType: Text.NativeRendering
            color: "#f8ffffff"
        }

        // Compact Borderless WWDC25 Clear 3D Liquid-Glass Password Pill
        Item {
            id: pillContainer
            anchors.horizontalCenter: parent.horizontalCenter
            width: passwordInput.text.length > 0 ? 272 : 246
            height: 46
            scale: passwordInput.text.length > 0 ? 1.014 : 1.0

            Behavior on width {
                NumberAnimation { duration: 220; easing.type: Easing.OutBack; easing.overshoot: 1.12 }
            }
            Behavior on scale {
                NumberAnimation { duration: 220; easing.type: Easing.OutCubic }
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
                smooth: true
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
                smooth: true
                property variant source: pillBgSource
                property real sourcePad: 64.0
                property vector2d boxSize: Qt.vector2d(pillContainer.width, pillContainer.height)
                property real shadowPad: 32.0
                property real radius: pillContainer.height * 0.5
                property real bevelWidth: 14.0
                property real maxThrow: 56.0
                property real volWidth: 22.0
                property real isError: root.errorText.length > 0 ? 1.0 : 0.0
                fragmentShader: "liquid_glass.frag.qsb"
            }

            TextInput {
                id: passwordInput
                anchors.left: parent.left
                anchors.right: submitBtn.left
                anchors.top: parent.top
                anchors.bottom: parent.bottom
                anchors.leftMargin: 16
                anchors.rightMargin: 8
                verticalAlignment: TextInput.AlignVCenter
                horizontalAlignment: TextInput.AlignLeft
                echoMode: TextInput.Password
                passwordCharacter: "•"
                passwordMaskDelay: 0
                font.family: root.uiFont
                font.pixelSize: 13
                font.letterSpacing: 2.2
                renderType: Text.NativeRendering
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
                    font.pixelSize: 13
                    font.weight: Font.Medium
                    font.letterSpacing: 0.0
                    renderType: Text.NativeRendering
                    color: "#dcffffff"
                }
            }

            // Borderless translucent circular submit button
            Rectangle {
                id: submitBtn
                width: 28
                height: 28
                radius: 14
                anchors.right: parent.right
                anchors.rightMargin: 9
                anchors.verticalCenter: parent.verticalCenter
                color: submitMouse.containsMouse ? "#48ffffff" : "#2effffff"
                border.width: 0
                scale: submitMouse.pressed ? 0.94 : (submitMouse.containsMouse ? 1.05 : 1.0)
                opacity: passwordInput.text.length > 0 && !root.isVerifying ? 1.0 : 0.0
                Behavior on opacity { NumberAnimation { duration: 140 } }
                Behavior on color { ColorAnimation { duration: 120 } }
                Behavior on scale { NumberAnimation { duration: 120; easing.type: Easing.OutCubic } }

                Text {
                    anchors.centerIn: parent
                    text: "→"
                    font.family: root.uiFont
                    font.pixelSize: 13
                    font.weight: Font.Bold
                    renderType: Text.NativeRendering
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

        // Quiet error caption below pill (hidden unless error)
        Text {
            anchors.horizontalCenter: parent.horizontalCenter
            text: root.errorText
            opacity: root.errorText.length > 0 ? 1.0 : 0.0
            font.family: root.uiFont
            font.pixelSize: 12
            font.weight: Font.Medium
            renderType: Text.NativeRendering
            color: "#ff7066"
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
