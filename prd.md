# RIVET
## Desktop Environment — Product & Design Specification
**Version:** 0.1 — Initial Design Blueprint  
**Status:** Concept and design decisions  
**Primary language:** Rust  
**Initial compositor:** Hyprland  
**Target platform:** Linux

---

# 1. Vision

Rivet is a custom, interactive Linux desktop experience built around one central philosophy:

> **Appear with purpose. Disappear with grace.**

Rivet should feel alive, responsive, fluid and personal without constantly demanding the user's attention.

It should not look like a reskinned GNOME, KDE or Windows desktop. It should have its own visual identity, interaction language and carefully designed components.

The interface should remain out of the way until the user needs it.

### Core principles

1. Minimal, but not boring.
2. Interactive, but not complicated.
3. Beautiful, but never at the expense of performance.
4. Customizable without requiring terminal knowledge.
5. Accessible to both beginners and experienced Linux users.
6. Designed to work on modest hardware as well as modern systems.

# 2. Overall visual identity

### Design direction

Rivet combines:
- Material-inspired interaction design.
- Strong, confident typography.
- Vibrant solid colours.
- Geometric wallpaper compositions.
- Clean monochromatic interface elements.
- Smooth, purposeful animations.

The design should have personality without becoming childish, excessively futuristic or visually noisy.

### Colours

The interface should adapt to its environment.

- Deep black and charcoal as foundational colours.
- White and off-white for typography and icons.
- Strong accent colours where appropriate.
- App-derived accent colours for the bottom-centre dock.
- Wallpaper-aware visual accents where useful.

The Dynamic Island should use a deep AMOLED-black appearance.

Avoid:
- Excessive neon.
- Unnecessary gradients.
- Overdone glassmorphism.
- Random decorative dots.
- Excessively thick controls.
- Generic AI-generated interface aesthetics.

# 3. Desktop layout

Rivet should not have a permanently visible traditional taskbar or dock.

The desktop consists of four primary interactive regions.

| Region | Responsibility |
|---|---|
| Top-centre | Dynamic Island |
| Bottom-left | Application Finder |
| Bottom-centre | Context-aware application dock |
| Bottom-right | System controls |

All four regions remain hidden when idle.

They appear when their associated function is needed or when the user interacts with their activation areas or shortcuts.

The wallpaper and open application windows should have room to breathe.

# 4. Dynamic Island

The Dynamic Island is one of Rivet' signature components.

It should be hidden when idle and appear when an activity deserves attention.

It is not a permanent dashboard.

### 4.1 Workspace switching

When the user switches workspaces through a keyboard shortcut or mouse gesture:

- The Dynamic Island appears.
- It communicates the newly selected workspace.
- It provides brief visual feedback.
- It retracts after the interaction.

### 4.2 Notifications

Notifications use a Vanta-inspired appearing-dot visual language.

When a notification arrives while the Dynamic Island is active:

1. A circular section emerges from one side of the Island.
2. The notification appears inside that section.
3. The existing activity remains visible on the other side.
4. The notification section retracts.
5. The Island returns to its previous state.

The notification must not unnecessarily interrupt the activity already being displayed.

### 4.3 Charging animation

Charging should have its own distinctive interaction.

When a charger is connected:

- The entire Dynamic Island expands into its charging state.
- The Island fills with a coloured battery representation.
- The filled portion corresponds to the current battery percentage.
- The remaining portion stays black.
- The filled portion has a continuous wave animation.
- The colour changes according to battery percentage.
- The Island shakes horizontally as part of the connection animation.
- A short battery-status message appears.

The animation should be smooth and should not consume excessive resources.

### 4.4 Music mode

When music starts:

- The Island expands.
- Album artwork appears.
- Track name and artist appear.
- A subtle audio-reactive animation is displayed.
- Playback controls become available through interaction.

When the user hovers over the active music Island:

- It expands further.
- Live synchronized lyrics appear.
- The currently sung lyric receives visual emphasis.
- Playback controls remain accessible.

When the pointer leaves, the lyrics disappear and the Island returns to its compact music state.

If lyrics are unavailable, the expanded Island should still provide music controls.

### 4.5 Dynamic Island design rule

Every activity must preserve the state of other activities.

For example, a notification arriving during music playback must not destroy or reset the music-player state.

# 5. Workspace overview

Rivet will include a workspace overview inspired by GNOME's overview functionality, but with its own visual design.

### Activation

- Three-finger downward swipe.
- Dedicated keyboard shortcut.

### Behaviour

- Displays windows belonging to the current workspace.
- Allows the user to inspect currently open windows.
- Allows switching to other workspaces from the overview.
- Supports selecting a window to focus it.

When the overview opens, the dedicated Application Finder region should also appear.

This makes application launching and window navigation accessible from one interaction.

# 6. Window management

Rivet should support both floating and tiling window management.

However, automatic tiling must not be forced on users.

### Rules

- Windows can operate in floating mode.
- Tiling can be activated when explicitly requested.
- Users can choose when to tile windows.
- The desktop should support keyboard shortcuts and mouse interactions.
- Window management should remain predictable.

The goal is to combine the flexibility of traditional desktop window management with the efficiency of tiling.

# 7. Application Finder

The Application Finder occupies the bottom-left region.

It should remain hidden until invoked.

It combines application searching, favourites, recent applications and the complete application library.

### Sections

**Favourites**
- Favourite applications appear at the top.
- Users can manage their favourite applications.

**Recent**
- Recently opened applications appear below favourites.

**All applications**
- Complete installed application library.
- Searchable and alphabetically organised.

### Keyboard interaction

- Typing searches applications.
- Arrow keys navigate results.
- Enter launches the selected application.
- Escape closes the Finder.
- Mouse interaction is also supported.

The Application Finder should be fast and usable without requiring a mouse.

# 8. Bottom-centre application dock

The dock is a context-aware application switcher, not a traditional permanently visible taskbar.

It appears when the user interacts with its activation area.

### Appearance

- The active application always occupies the centre.
- Its icon is noticeably larger than surrounding icons.
- Its accent colour becomes the dominant dock accent.
- The accent colour can be derived from the application's icon.
- Other currently running applications appear smaller on either side.
- Switching applications smoothly moves the newly active application into the centre.

### Application visibility

The dock displays currently running applications.

Favourite applications do not remain permanently pinned to the dock.

Favourites are available through the Application Finder instead.

### Window previews

When hovering over an application icon:

- Previews of its open windows appear above the dock.
- Window titles are displayed.
- Clicking a preview focuses that window.
- Applications with multiple windows should expose their individual previews.

### Drag-and-drop

The dock should support:

- Dragging applications between positions.
- Rearranging running application icons.
- Dragging files onto application icons to open them with those applications.

Animations should remain smooth and restrained.

# 9. System controls

The bottom-right region provides quick system controls.

It should be clean and compact.

**Absolutely no aeroplane cockpit dashboards.**

### Essential controls

- Wi-Fi
- Bluetooth
- Volume
- Brightness
- Battery information
- Night light
- Power options

Advanced settings should open separately rather than overcrowding the panel.

The panel should be accessible through its activation area and keyboard shortcuts.

# 10. Lock screen

The lock screen should have a distinct identity while remaining consistent with the rest of Rivet.

### Visual direction

Inspired by the expressive typography and interaction language of Material-style mobile lock screens, particularly Pixel, without copying Pixel OS.

### Normal state

- Wallpaper fills the screen.
- Large, centred clock.
- Heavy, bold typography.
- Distinctive typeface: expressive and characterful without looking childish or excessively funky.
- Date beneath the clock.
- Minimal status information.
- Very limited notification indicators.
- Authentication when unlocking.

The clock should be a major visual element, not a small piece of information placed in a corner.

### Wallpaper direction

Use vibrant, solid colours and strong geometric compositions.

The wallpaper should have personality.

Avoid dull, washed-out palettes and overly complicated imagery.

### Music state

When music is active:

- Album artwork appears.
- Track title and artist appear.
- Media controls become available.
- Live lyrics appear between the clock/date section and the media player.
- The currently sung lyric is highlighted.

The music experience should complement the wallpaper instead of filling the entire lock screen with information.

### Privacy

Private notification content must not be exposed on the lock screen without authentication.

# 11. Rust and technical architecture

Rust should be the primary programming language for Rivet.

It should handle the custom shell, graphical components, event handling and system integration.

### Initial technology direction

| Technology | Intended role |
|---|---|
| Rust | Primary development language |
| Hyprland | Initial Wayland compositor |
| Iced or Slint | Candidate GUI framework |
| Tokio | Asynchronous operations |
| zbus | D-Bus communication |
| Wayland protocols | Desktop integration |

These are initial candidates, not final technical commitments.

### Existing Linux infrastructure

Rivet should reuse established Linux services where possible.

Examples include:

- NetworkManager for networking.
- PipeWire for audio.
- UPower for battery information.
- BlueZ for Bluetooth.
- Polkit for authorization.
- Existing Linux authentication and session infrastructure.

We should avoid reinventing working system services.

### Architecture principles

- Modular components.
- Clear separation between UI and system logic.
- Asynchronous operations where appropriate.
- Low memory consumption.
- Graceful error handling.
- Independent component testing.
- Accessibility support.

# 12. Performance and hardware support

Rivet must not be designed exclusively for expensive hardware.

Performance testing should include older hardware.

Initial baseline:

- Intel HD 520 integrated graphics.
- 8 GB RAM.
- Older Intel laptop hardware.

### Performance goals

- Smooth animations without unnecessary GPU load.
- Minimal idle resource consumption.
- Efficient background processes.
- No unnecessary polling.
- Reduced animation mode.
- Graceful degradation on weaker hardware.

The desktop should remain usable even when visual effects are disabled.

# 13. Accessibility and usability

Rivet should be usable by people with different levels of Linux experience.

Planned support:

- Keyboard navigation.
- Mouse interaction.
- Configurable shortcuts.
- Adjustable animation intensity.
- High-contrast options.
- Screen-reader compatibility.
- Scalable interface elements.
- Clear settings and configuration.

Customization should not require editing configuration files manually.

Advanced users can still have access to deeper configuration.

# 14. Open-source philosophy

Rivet is intended to become a public GitHub project.

The goal is for everyone to enjoy it, use it and eventually contribute to it.

### Project principles

- Open development.
- Clear documentation.
- Meaningful commit history.
- Proper licensing.
- Credits for third-party technologies.
- Reproducible builds.
- Installation instructions.
- Issue tracking and contribution guidelines.

### Repository direction

Keep the project modular, with clearly separated components.

Potential structure:

```text
rivet/
├── crates/
│   ├── shell/
│   ├── dynamic-island/
│   ├── app-finder/
│   ├── dock/
│   ├── system-controls/
│   ├── overview/
│   └── lock-screen/
├── assets/
├── docs/
├── scripts/
├── tests/
├── README.md
├── LICENSE
└── CONTRIBUTING.md
```

This is a proposed structure, not a requirement to create every module immediately.

# 15. Development philosophy

Rivet should be developed incrementally.

We should not ask an AI coding agent to generate the entire desktop environment in one enormous operation.

Instead:

1. Establish the architecture.
2. Select and test the GUI framework.
3. Build one component.
4. Test it on real hardware.
5. Review its code and performance.
6. Integrate it with the rest of the shell.
7. Document it.
8. Move to the next component.

Antigravity can assist with implementation, while design decisions, architecture, testing and code review remain deliberate parts of development.

# 16. Decisions still open

The following should not be treated as finalized:

- Final Rust GUI framework.
- Exact visual dimensions and animation timings.
- Exact colour thresholds for battery states.
- Final wallpaper and typography system.
- Notification behaviour when the Dynamic Island is idle.
- Detailed system-control layout.
- Accessibility implementation.
- Final repository and release structure.
- Packaging and distribution support.
- Whether Rivet eventually supports compositors other than Hyprland.

These decisions should be made as development progresses.

---

# Final design philosophy

Rivet is not supposed to look like another Linux desktop with a different theme.

It should feel like a coherent environment where every interaction has a purpose.

The interface stays hidden when it has nothing to do.

When something happens, it responds beautifully.

When the user needs something, it appears immediately.

When the user is working, it gets out of the way.

**RIVET — Appear with purpose. Disappear with grace.**