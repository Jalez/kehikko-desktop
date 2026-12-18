Feature: The web runtime
  Chromium for native views comes as a folder of its own: CEF's framework and five helper apps, sealed with the
  hash of every file. The app checks a folder before it loads anything from it, and loads only exactly the runtime
  it was built for.

  @launch
  Scenario: The runtime shows a page and leaves nothing behind
    Given the runtime built for this Mac
    When the probe starts it
    Then it is "ready"
    And Chromium was loaded
    And the page drew a frame
    And no helper process is left once it stops

  @app
  Scenario: Inside Kehikot.app the runtime shows a page
    Given Kehikot.app built with the runtime
    When the probe starts it from inside the app
    Then it is "ready"
    And Chromium was loaded
    And the page drew a frame
    And no helper process is left once it stops

  @app
  Scenario: Inside Kehikot.app a missing helper is refused before anything loads
    Given a copy of Kehikot.app built with the runtime
    And "Contents/Frameworks/Kehikot Web Helper (Renderer).app/Contents/Info.plist" is removed from it
    When the probe starts it from inside the app
    Then it is "refused"
    And the reason names "Kehikot Web Helper (Renderer).app/Contents/Info.plist"
    And Chromium was not loaded

  Scenario: Without a runtime nothing is loaded
    Given no runtime
    When the probe starts it
    Then it is "absent"
    And Chromium was not loaded

  Scenario: A changed byte is refused by the file's name
    Given a copy of the runtime
    And one byte of "Chromium Embedded Framework.framework/Chromium Embedded Framework" in it is changed
    When the probe starts it
    Then it is "refused"
    And the reason names "Chromium Embedded Framework.framework/Chromium Embedded Framework"
    And Chromium was not loaded

  Scenario: A file added to the runtime is refused
    Given a copy of the runtime
    And a file "Kehikot Web Helper (Renderer).app/Contents/MacOS/inject.dylib" is added to it
    When the probe starts it
    Then it is "refused"
    And the reason names "inject.dylib"
    And Chromium was not loaded

  Scenario: A file missing from the runtime is refused
    Given a copy of the runtime
    And "Kehikot Web Helper (GPU).app/Contents/Info.plist" is removed from it
    When the probe starts it
    Then it is "refused"
    And the reason names "Kehikot Web Helper (GPU).app/Contents/Info.plist"

  Scenario: A runtime for the other architecture is refused
    Given a copy of the runtime
    And its runtime.json says it is built for "the other architecture"
    When the probe checks it
    Then it is "refused"
    And the reason names "this Mac is"

  Scenario: A runtime of another CEF is refused
    Given a copy of the runtime
    And its runtime.json says it is CEF "1.0.0"
    When the probe checks it
    Then it is "refused"
    And the reason names "CEF 1.0.0"

  Scenario: Each helper may do what its processes need, and no more
    Given the runtime built for this Mac
    Then "Kehikot Web Helper (Renderer)" may compile code at run time
    And "Kehikot Web Helper (GPU)" may compile code at run time
    And "Kehikot Web Helper (Plugin)" may load code it was not built with
    And "Kehikot Web Helper (Renderer)" may not load code it was not built with

  @signed
  Scenario: The signed runtime is the app's, hardened and notarized
    Given the runtime built for this Mac
    Then every helper app is signed by the app's team with the hardened runtime
    And Gatekeeper accepts every helper app as notarized
