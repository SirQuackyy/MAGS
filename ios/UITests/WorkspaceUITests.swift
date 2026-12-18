import XCTest

final class WorkspaceUITests:XCTestCase {
    let app=XCUIApplication()
    override func setUpWithError() throws {
        continueAfterFailure=false
        app.launchArguments=["--check-workspace","-phone.appearance","Studio","-phone.start","Inbox"]
        if name.contains("testAutomaticReconnect") {app.launchArguments.append("--check-reconnect")}
        if name.contains("testLiveList") {app.launchArguments.append("--check-live-list")}
        if name.contains("testWaitingForMergeReview") {app.launchArguments.append("--check-waiting-merge")}
        app.launch()
    }
    func button(_ name:String)->XCUIElement {
        let button=app.buttons[name].firstMatch
        XCTAssertTrue(button.waitForExistence(timeout:20),"Expected "+name)
        return button
    }
    func shot(_ name:String) {
        let image=XCTAttachment(screenshot:XCUIScreen.main.screenshot())
        image.name=name
        image.lifetime = .keepAlways
        add(image)
    }
    func testNavigationAndPreferences(){
        XCTAssertTrue(app.staticTexts["Inbox"].firstMatch.waitForExistence(timeout:25))
        Thread.sleep(forTimeInterval:6)
        shot("Inbox")
        button("editor.tab.Runs").tap()
        XCTAssertTrue(app.buttons["runs.item.mac-18c9dfaf-1883-4ab5-97c7-69f799843041/salvage"].firstMatch.waitForExistence(timeout:10))
        shot("Runs")
        button("editor.tab.Tools").tap()
        XCTAssertTrue(app.staticTexts["Pinned"].firstMatch.waitForExistence(timeout:15))
        shot("Tools")
        button("Edit pinned tools").tap()
        XCTAssertTrue(app.navigationBars["Edit pinned tools"].waitForExistence(timeout:10))
        button("Done").tap()
        button("editor.tab.Files").tap()
        XCTAssertTrue(app.staticTexts["Checkpoint 73"].firstMatch.waitForExistence(timeout:10))
        Thread.sleep(forTimeInterval:4)
        shot("Files")
        button("editor.tab.Inbox").tap()
        button("workspace.customize").tap()
        XCTAssertTrue(app.navigationBars["Customize"].waitForExistence(timeout:10))
        shot("Customize")
        button("Done").tap()
        button("workspace.new").tap()
        XCTAssertTrue(app.navigationBars["New work"].waitForExistence(timeout:10))
        shot("New work")
        button("work.review").tap()
        XCTAssertTrue(app.navigationBars["Review request"].waitForExistence(timeout:10))
        shot("Review request")
    }
    func testInspectAndCancel(){
        let open=app.buttons.matching(NSPredicate(format:"label CONTAINS 'Review asset'")).firstMatch
        XCTAssertTrue(open.waitForExistence(timeout:25))
        open.tap()
        XCTAssertTrue(app.buttons["Review import…"].waitForExistence(timeout:10))
        let ready=NSPredicate(format:"enabled == true")
        let result=XCTWaiter.wait(for:[XCTNSPredicateExpectation(predicate:ready,object:app.buttons["Review import…"])],timeout:20)
        XCTAssertEqual(result,.completed)
        _=button("Front angle")
        shot("Asset")
        button("Rear angle").tap()
        button("Front angle").tap()
        button("Review import…").tap()
        XCTAssertTrue(app.navigationBars["Review import"].waitForExistence(timeout:10))
        shot("Review import")
        button("Go back").tap()
        XCTAssertTrue(app.buttons["Review import…"].waitForExistence(timeout:10))
    }
    func testGraphAndActivity(){
        button("editor.tab.Runs").tap()
        let run=app.buttons.matching(NSPredicate(format:"label CONTAINS 'Salvage pickups'")).firstMatch
        XCTAssertTrue(run.waitForExistence(timeout:15))
        run.tap()
        XCTAssertTrue(app.buttons["Activity"].firstMatch.waitForExistence(timeout:12))
        shot("Graph")
        button("Activity").tap()
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format:"label CONTAINS 'owner label'")).firstMatch.waitForExistence(timeout:15))
        shot("Activity")
        button("Changes").tap()
        XCTAssertTrue(app.staticTexts["PickupLabel.cs"].firstMatch.waitForExistence(timeout:10))
        shot("Changes")
    }
    private func labelled(_ title:String)->XCUIElement {
        let result=app.buttons.matching(NSPredicate(format:"label CONTAINS[c] %@",title)).firstMatch
        XCTAssertTrue(result.waitForExistence(timeout:12),title)
        return result
    }
    func testFilesToBrief(){
        button("editor.tab.Files").tap()
        if app.buttons["Grid view"].exists {button("Grid view").tap()}
        button("List view").tap()
        button("Grid view").tap()
        labelled("FieldRadio.obj").tap()
        button("Add to brief").tap()
        XCTAssertTrue(app.navigationBars["New work"].waitForExistence(timeout:12))
        XCTAssertTrue(app.staticTexts["FieldRadio.obj"].firstMatch.waitForExistence(timeout:10))
        button("Cancel").tap()
        XCTAssertTrue(app.buttons["List view"].firstMatch.waitForExistence(timeout:10))
    }
    func testLiveList(){
        button("editor.tab.Runs").tap()
        let row=labelled("Salvage pickups")
        XCTAssertTrue(row.label.contains("Running"))
        XCTAssertFalse(row.label.contains("Last seen"))
        XCTAssertTrue(app.buttons.matching(NSPredicate(format:"label CONTAINS 'Mac connected'")).firstMatch.waitForExistence(timeout:6))
        shot("Mac activity")
    }
    func testWaitingForMergeReview(){
        button("editor.tab.Runs").tap()
        labelled("Pickup labels").tap()
        button("Changes").tap()
        XCTAssertTrue(app.staticTexts["Checks passed"].firstMatch.waitForExistence(timeout:10))
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format:"label CONTAINS %@", "Waiting for the Mac to share the merge review")).firstMatch.waitForExistence(timeout:10))
        XCTAssertFalse(app.staticTexts["Ready to merge"].exists)
        XCTAssertFalse(app.buttons["Review changes and merge"].exists)
        shot("Checks passed, waiting for review")
    }
    func testUnifiedRuns(){
        button("editor.tab.Runs").tap()
        let running=labelled("Salvage pickups")
        XCTAssertTrue(running.label.contains("2 of 4 tasks"))
        XCTAssertTrue(running.label.contains("Studio Mac"))
        XCTAssertTrue(running.label.contains("Running"))
        XCTAssertFalse(app.buttons["All workflows & recovery"].exists)
        _=labelled("Module visibility")
        _=labelled("Pickup labels")
        button("Active").tap()
        XCTAssertFalse(app.buttons.matching(NSPredicate(format:"label CONTAINS 'Module visibility'")).firstMatch.exists)
        _=labelled("Salvage pickups")
        let search=app.textFields["Find a run or computer"]
        XCTAssertTrue(search.waitForExistence(timeout:8))
        search.tap()
        search.typeText("module")
        button("Search all runs").tap()
        _=labelled("Module visibility")
        XCTAssertFalse(app.buttons.matching(NSPredicate(format:"label CONTAINS 'Salvage pickups'")).firstMatch.exists)
        button("Clear search").tap()
        button("Issues").tap()
        XCTAssertTrue(app.staticTexts["No runs need attention"].waitForExistence(timeout:8))
        button("History").tap()
        XCTAssertTrue(app.staticTexts["No finished runs yet"].waitForExistence(timeout:8))
        button("All").tap()
        button("runs.backlog").tap()
        XCTAssertTrue(app.navigationBars["Backlog"].waitForExistence(timeout:12))
        _=button("Add to backlog")
    }
    func testRunActions(){
        button("editor.tab.Runs").tap()
        button("Active").tap()
        labelled("Salvage pickups").tap()
        button("Changes").tap()
        button("Run details and actions").tap()
        XCTAssertTrue(app.staticTexts["2 of 4 tasks done"].firstMatch.waitForExistence(timeout:12))
        _=button("Pause run")
        _=button("Cancel run")
        XCTAssertFalse(app.staticTexts["Task graph"].exists)
        shot("Run actions")
        button("Cancel run").tap()
        let alert=app.alerts.firstMatch
        XCTAssertTrue(alert.buttons["Keep run"].waitForExistence(timeout:8))
        XCTAssertTrue(alert.buttons["Cancel run"].exists)
        shot("Confirm cancellation")
        alert.buttons["Keep run"].tap()
        XCTAssertTrue(alert.waitForNonExistence(timeout:8))
        XCTAssertTrue(app.buttons["Pause run"].waitForExistence(timeout:8))
    }
    func testPlan(){
        button("editor.tab.Runs").tap()
        button("Review").tap()
        shot("Review filter")
        labelled("Module visibility").tap()
        XCTAssertTrue(app.buttons["Plan"].firstMatch.waitForExistence(timeout:10))
        shot("Plan")
        button("Activity").tap()
        XCTAssertTrue(app.staticTexts["Latest update"].waitForExistence(timeout:10))
    }
    func testProjectEngine(){
        button("editor.tab.Files").tap()
        button("Project graph").tap()
        XCTAssertTrue(app.staticTexts["Checkpoint 17"].firstMatch.waitForExistence(timeout:12))
        shot("Project graph")
        let field=app.textFields.firstMatch
        field.tap()
        field.typeText("CrewMotor\n")
        let hit=app.buttons.containing(NSPredicate(format:"label CONTAINS %@", "CrewMotor.cs")).firstMatch
        XCTAssertTrue(hit.waitForExistence(timeout:10))
        hit.tap()
        XCTAssertTrue(app.navigationBars["Dependencies"].waitForExistence(timeout:10))
        shot("File relationships")
        let asset=app.buttons.containing(NSPredicate(format:"label CONTAINS %@", "Crew.prefab")).firstMatch
        XCTAssertTrue(asset.waitForExistence(timeout:10))
        asset.tap()
        button("View saved hierarchy").tap()
        let root=app.buttons.containing(NSPredicate(format:"label CONTAINS %@", "Crew")).firstMatch
        XCTAssertTrue(root.waitForExistence(timeout:10))
        root.tap()
        XCTAssertTrue(app.staticTexts["CrewMotor"].firstMatch.waitForExistence(timeout:10))
        shot("Saved object")
        for _ in 0..<4 { app.navigationBars.buttons.firstMatch.tap() }
        app.swipeUp()
        button("Unity comparisons").tap()
        let row=app.buttons.containing(NSPredicate(format:"label CONTAINS %@", "C# compilation")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout:12))
        row.tap()
        XCTAssertTrue(app.staticTexts["Agreement"].firstMatch.waitForExistence(timeout:10))
        shot("Comparison details")
    }

    func testConnections(){
        button("Project options").tap()
        button("Connections").tap()
        XCTAssertTrue(app.navigationBars["Connections"].waitForExistence(timeout:12))
        XCTAssertFalse(app.buttons["Approve Mac sign-in"].exists)
        XCTAssertTrue(app.staticTexts["Mac connections"].exists)
        XCTAssertTrue(app.staticTexts["Cloud files can be up to date while Mac controls are unavailable."].exists)
        shot("Connections")
    }
    func testAutomaticReconnect(){
        button("Project options").tap()
        button("Connections").tap()
        let waiting=app.buttons.matching(NSPredicate(format:"label CONTAINS %@", "Waiting for project controls")).firstMatch
        XCTAssertTrue(waiting.waitForExistence(timeout:10))
        let rows=app.buttons.matching(NSPredicate(format:"identifier BEGINSWITH %@", "connections."))
        shot("Waiting for project controls")
        XCTAssertEqual(rows.count,1)
        XCTAssertTrue(rows.firstMatch.identifier.hasPrefix("connections.runner."))
        XCTAssertFalse(rows.firstMatch.label.contains("Old Mac hostname"))
        let ready=app.buttons.matching(NSPredicate(format:"label CONTAINS %@", "Ready for Mac controls")).firstMatch
        XCTAssertTrue(ready.waitForExistence(timeout:15))
        XCTAssertFalse(waiting.exists)
        XCTAssertEqual(rows.count,1)
        XCTAssertTrue(rows.firstMatch.identifier.hasPrefix("connections.feed."))
        XCTAssertTrue(rows.firstMatch.label.contains("Studio Mac"))
        shot("Automatically reconnected")
    }
    func testMergeReview(){
        button("editor.tab.Runs").tap()
        button("Review").tap()
        labelled("Pickup labels").tap()
        button("Changes").tap()
        XCTAssertTrue(app.staticTexts["Required checks"].waitForExistence(timeout:15))
        shot("Merge review")
        button("merge.file.Assets/UI/Salvage/PickupLabel.cs").tap()
        _=button("Wrap lines")
        button("Wrap lines").tap()
        button("Wrap lines").tap()
        shot("Diff")
        button("Comment on change").tap()
        XCTAssertTrue(app.navigationBars["Comments"].waitForExistence(timeout:10))
        shot("Comments")
        button("Done").tap()
        button("Back to review").tap()
        labelled("Review changes and merge").tap()
        XCTAssertTrue(app.navigationBars["Review merge"].waitForExistence(timeout:15))
        shot("Full review")
    }
}
