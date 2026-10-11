# context-menu-suppression Specification

## Purpose

Define that the application suppresses the native webview context menu throughout its UI.

## Requirements

### Requirement: Native context menu suppressed
The application SHALL NOT show the native webview context menu in response to a right-click or the context-menu key anywhere in its UI.

#### Scenario: Right-click anywhere
- **WHEN** a `contextmenu` event is dispatched on any element in the document
- **THEN** the event's default action is prevented and no native menu appears
