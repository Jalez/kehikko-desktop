Feature: WebKit controls a native surface in the bundled desktop shell

  @app @launch
  Scenario: A page accepts Japanese composition and can be frozen during a move
    Given the packaged shell and a loopback host
    When the host opens a surface and types through its private DevTools socket
    Then the page receives Japanese text and a snapshot decodes in WebKit
    And the host can hide, move and close the surface
