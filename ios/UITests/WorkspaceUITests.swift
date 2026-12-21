import XCTest

final class WorkspaceUITests:XCTestCase {
    let app=XCUIApplication()
    override func setUpWithError() throws {
        continueAfterFailure=false
        app.launchArguments=["--check-workspace","-phone.appearance","Studio","-phone.start","Inbox"]
        if name.contains("testAutomaticReconnect") {app.launchArguments.append("--check-reconnect")}
        if name.contains("testLiveList") {app.launchArguments.append("--check-live-list")}
        if name.contains("testRunActions") {app.launchArguments.append("--check-run-actions")}
        if name.contains("testQuarantinedTaskReceipt") {app.launchArguments.append("--check-quarantined")}
        if name.contains("testRepairNeededTaskReceipt") {app.launchArguments.append("--check-repair-needed")}
        if name.contains("testDevlogReceiptRecovery") {app.launchEnvironment["MAGS_TEST_VIDEO_RECEIPT"]="pending"}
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
        let cancelWorkflow=button("Cancel workflow")
        let ready=NSPredicate(format:"enabled == true")
        XCTAssertEqual(XCTWaiter.wait(for:[XCTNSPredicateExpectation(predicate:ready,object:cancelWorkflow)],timeout:8),.completed)
        XCTAssertFalse(app.staticTexts["Task graph"].exists)
        shot("Run actions")
        cancelWorkflow.tap()
        let alert=app.alerts.firstMatch
        XCTAssertTrue(alert.buttons["Keep run"].waitForExistence(timeout:8))
        XCTAssertTrue(alert.buttons["Cancel workflow"].exists)
        shot("Confirm cancellation")
        alert.buttons["Keep run"].tap()
        XCTAssertTrue(alert.waitForNonExistence(timeout:8))
        XCTAssertTrue(app.buttons["Pause run"].waitForExistence(timeout:8))
    }
    func testDevlogReceiptRecovery(){
        func openDevlog(){
            button("editor.tab.Runs").tap()
            labelled("Salvage pickups").tap()
            button("Changes").tap()
            button("Run details and actions").tap()
            let disclosure=app.buttons["Devlog video"].firstMatch
            for _ in 0..<6 {
                if disclosure.isHittable {break}
                app.swipeUp()
            }
            XCTAssertTrue(disclosure.isHittable)
            disclosure.tap()
            let from=app.coordinate(withNormalizedOffset:CGVector(dx:0.5,dy:0.77))
            let to=app.coordinate(withNormalizedOffset:CGVector(dx:0.5,dy:0.51))
            from.press(forDuration:0.08,thenDragTo:to)
        }
        openDevlog()
        let pending=app.descendants(matching:.any)["film.receipt-pending"].firstMatch
        XCTAssertTrue(pending.waitForExistence(timeout:12))
        XCTAssertGreaterThan(pending.frame.minY,app.navigationBars["Run actions"].frame.maxY)
        shot("Cloud video receipt pending")
        let render=app.buttons["Render with ElevenLabs v4…"].firstMatch
        for _ in 0..<5 {
            if render.exists {break}
            app.swipeUp()
        }
        XCTAssertTrue(render.exists)
        XCTAssertFalse(render.isEnabled)

        // Reopening against a recovered receipt shows the original cut.
        app.terminate()
        app.launchEnvironment["MAGS_TEST_VIDEO_RECEIPT"]="ready"
        app.launch()
        openDevlog()
        let watch=button("Watch · 45s · ElevenLabs v4")
        XCTAssertTrue(watch.isEnabled && watch.isHittable)
        XCTAssertFalse(pending.exists)
        shot("Recovered cloud video")
    }
    func testQuarantinedTaskReceipt(){
        checkTaskReceipt(containing:"An operator closed this attempt")
    }
    func testRepairNeededTaskReceipt(){
        checkTaskReceipt(containing:"waits for a verified repair")
    }
    private func checkTaskReceipt(containing message:String) {
        button("editor.tab.Runs").tap()
        button("Active").tap()
        labelled("Salvage pickups").tap()
        button("Changes").tap()
        button("Run details and actions").tap()
        let task=labelled("Show owner")
        if !task.isHittable { app.swipeUp() }
        task.tap()
        let check=app.buttons["Check execution record"].firstMatch
        for _ in 0..<3 {
            if check.isHittable { break }
            app.swipeUp()
        }
        XCTAssertTrue(check.isHittable)
        check.tap()
        let receipt=app.staticTexts.matching(NSPredicate(format:"label CONTAINS %@", message)).firstMatch
        if !receipt.waitForExistence(timeout:5) { app.swipeUp() }
        XCTAssertTrue(receipt.waitForExistence(timeout:12))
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
        XCTAssertTrue(app.navigationBars["Project graph"].exists)
        app.swipeUp()
        XCTAssertFalse(app.buttons["Unity comparisons"].exists)
    }

    func testConnections(){
        button("Project options").tap()
        button("Connections").tap()
        XCTAssertTrue(app.navigationBars["Connections"].waitForExistence(timeout:12))
        XCTAssertFalse(app.buttons["Approve Mac sign-in"].exists)
        XCTAssertFalse(app.buttons["Unity comparisons"].exists)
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
        let file=app.buttons["merge.file.Assets/UI/Salvage/PickupLabel.cs"].firstMatch
        let review=app.collectionViews.firstMatch
        for _ in 0..<4 where !file.exists || !file.isHittable {review.swipeUp()}
        XCTAssertTrue(file.exists && file.isHittable,"Expected the verified file in the scrollable changes list")
        file.tap()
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
