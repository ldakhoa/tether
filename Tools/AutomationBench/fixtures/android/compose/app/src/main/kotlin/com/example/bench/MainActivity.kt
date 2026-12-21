package com.example.bench

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

/**
 * The benchmark fixture in Jetpack Compose. Every control carries a test tag that is exposed as its
 * resource id, so the accessibility tree names it the way the Views fixture does. It writes the same
 * event log as the other fixtures (see Tools/AutomationBench/README.md).
 */
class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        BenchLog.open(this)
        BenchLog.launch()
        setContent {
            MaterialTheme {
                // Android 15 draws an app that targets it edge to edge. Keep every screen clear
                // of the system bars: a label under a tall status bar (one with a display
                // cutout) is hidden from accessibility clients, and drivers that skip hidden
                // views then cannot find it.
                Box(
                    Modifier.fillMaxSize().safeDrawingPadding()
                        .semantics { testTagsAsResourceId = true },
                ) { Bench() }
            }
        }
    }
}

private val NAMES = listOf("Alpha", "Bravo", "Charlie", "Delta", "Echo")

@Composable
private fun Tagged(tag: String, text: String) {
    Text(text, Modifier.testTag(tag).semantics { contentDescription = text }, fontSize = 18.sp)
}

@Composable
private fun Action(text: String, tag: String, modifier: Modifier = Modifier, onTap: (Int) -> Unit) {
    Button(onClick = { onTap(BenchLog.tap(tag)) }, modifier = modifier.testTag(tag)) { Text(text) }
}

@Composable
private fun Bench() {
    var screen by remember { mutableStateOf("home") }
    var status by remember { mutableStateOf("Ready") }
    var flag by remember { mutableStateOf(false) }
    var right by remember { mutableStateOf(false) }
    var sheetOpen by remember { mutableStateOf(false) }
    val order = remember { mutableStateListOf(*NAMES.toTypedArray()) }

    fun go(name: String) {
        screen = name
        BenchLog.screen(name)
    }

    BackHandler(enabled = screen != "home") { go("home") }

    when (screen) {
        "home" -> Home(
            status = status,
            flag = flag,
            right = right,
            onNow = { n -> status = "Now $n"; BenchLog.state("btn_now", "status", status) },
            // The state changes after the delay, as on every fixture.
            onLater = { n -> pendingLater = n },
            onFlag = { on ->
                BenchLog.tap("sw_flag")
                flag = on
                status = if (on) "Flag on" else "Flag off"
                BenchLog.state("sw_flag", "status", status, "value", on)
            },
            onMove = { n -> right = !right; status = "Moved $n"; BenchLog.state("btn_moving", "status", status, "right", right) },
            onNavigate = { _, name -> go(name) },
            onSheet = { sheetOpen = true; BenchLog.screen("sheet") },
        )
        "details" -> Page("detail_title", "Details", "btn_detail_back", "Close details", onClose = { go("home") }) {
            Tagged("detail_value", "Detail 1")
        }
        "list" -> ListPage(onClose = { go("home") })
        "dups" -> DupsPage(onClose = { go("home") })
        "reorder" -> ReorderPage(order, onClose = { go("home") })
    }

    LaunchedEffect(pendingLater) {
        val n = pendingLater
        if (n > 0) {
            delay(450)
            status = "Later $n"
            BenchLog.state("btn_later", "status", status)
            pendingLater = 0
        }
    }

    if (sheetOpen) {
        var text by remember { mutableStateOf("") }
        AlertDialog(
            // A dialog is its own window, so it needs the test-tag switch the main content has.
            modifier = Modifier.semantics { testTagsAsResourceId = true },
            onDismissRequest = { sheetOpen = false; go("home") },
            title = { Text("Add a note") },
            text = {
                Column {
                    TextField(
                        value = text,
                        onValueChange = { text = it; BenchLog.state("sheet_field", "text", it) },
                        placeholder = { Text("Note") },
                        singleLine = true,
                        modifier = Modifier.testTag("sheet_field"),
                    )
                    Tagged("sheet_echo", "Typed: $text")
                }
            },
            confirmButton = {
                Action("Done", "btn_sheet_done") {
                    status = "Note: $text"
                    sheetOpen = false
                    BenchLog.state("btn_sheet_done", "status", status)
                    go("home")
                }
            },
        )
    }
}

/** The tap number of an "Apply later" press whose change is still waiting out its delay. */
private var pendingLater by mutableStateOf(0)

@Composable
private fun Home(
    status: String,
    flag: Boolean,
    right: Boolean,
    onNow: (Int) -> Unit,
    onLater: (Int) -> Unit,
    onFlag: (Boolean) -> Unit,
    onMove: (Int) -> Unit,
    onNavigate: (String, String) -> Unit,
    onSheet: () -> Unit,
) {
    val shift by animateDpAsState(if (right) 120.dp else 0.dp, tween(300), label = "slide")
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp)) {
        Tagged("status", status)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Action("Apply now", "btn_now", onTap = onNow)
            Action("Apply later", "btn_later", onTap = onLater)
        }
        Row(Modifier.fillMaxWidth()) {
            Text("Notifications", Modifier.padding(end = 12.dp))
            Switch(checked = flag, onCheckedChange = onFlag, modifier = Modifier.testTag("sw_flag"))
        }
        Box(Modifier.fillMaxWidth()) {
            Action("Slide", "btn_moving", Modifier.offset(x = shift), onTap = onMove)
        }
        Action("Open details", "nav_details") { onNavigate("nav_details", "details") }
        Action("Open list", "nav_list") { onNavigate("nav_list", "list") }
        Action("Duplicates", "nav_dups") { onNavigate("nav_dups", "dups") }
        Action("Reorder", "nav_reorder") { onNavigate("nav_reorder", "reorder") }
        Action("Open sheet", "btn_sheet") { onSheet() }
    }
}

@Composable
private fun Page(statusTag: String, initial: String, closeTag: String, closeText: String, onClose: () -> Unit, extra: @Composable () -> Unit = {}) {
    Column(Modifier.fillMaxSize().padding(16.dp)) {
        Tagged(statusTag, initial)
        extra()
        Action(closeText, closeTag) { onClose() }
    }
}

@Composable
private fun ListPage(onClose: () -> Unit) {
    var status by remember { mutableStateOf("No row picked") }
    Column(Modifier.fillMaxSize().padding(16.dp)) {
        Tagged("list_status", status)
        Action("Close list", "btn_list_back") { onClose() }
        LazyColumn(Modifier.testTag("list").fillMaxWidth()) {
            items(200) { i ->
                Text(
                    "Row $i",
                    Modifier.fillMaxWidth().padding(vertical = 12.dp).testTag("row_$i").clickable {
                        BenchLog.tap("row_$i")
                        status = "Picked row $i"
                        BenchLog.state("row_$i", "status", status)
                    },
                )
            }
        }
    }
}

@Composable
private fun DupsPage(onClose: () -> Unit) {
    var status by remember { mutableStateOf("No edit") }
    Column(Modifier.fillMaxSize().padding(16.dp)) {
        Tagged("dup_status", status)
        listOf("A", "B", "C").forEachIndexed { k, name ->
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text("Item $name")
                Action("Edit", "dup_$k") { status = "Edited $k"; BenchLog.state("dup_$k", "status", status) }
            }
        }
        Action("Close duplicates", "btn_dups_back") { onClose() }
    }
}

@Composable
private fun ReorderPage(order: MutableList<String>, onClose: () -> Unit) {
    var status by remember { mutableStateOf("Not picked") }
    Column(Modifier.fillMaxSize().padding(16.dp)) {
        Tagged("order_status", status)
        for (name in order.toList()) {
            Action(name, "item_$name") {
                status = "Picked $name"
                BenchLog.state("item_$name", "status", status, "order", ArrayList(order))
            }
        }
        Action("Reverse order", "btn_shuffle") {
            order.reverse()
            BenchLog.state("btn_shuffle", "order", ArrayList(order))
        }
        Action("Close reorder", "btn_reorder_back") { onClose() }
    }
}
