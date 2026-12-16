// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.net.Uri
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import io.github.stevy2191.opnterm.AppState
import io.github.stevy2191.opnterm.Screen
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.opnterm_mobile.ConfPreview
import uniffi.opnterm_mobile.DeviceSheet
import uniffi.opnterm_mobile.NetworkChoice
import uniffi.opnterm_mobile.NetworkFormInput
import uniffi.opnterm_mobile.NetworkInfo
import uniffi.opnterm_mobile.NetworkTone
import uniffi.opnterm_mobile.QrCode
import uniffi.opnterm_mobile.TestStepInfo
import uniffi.opnterm_mobile.networkUseChoices
import uniffi.opnterm_mobile.previewNetworkConf

/** The largest file read; the core says why a larger one is refused. */
private const val MAX_CONF_BYTES = 64 * 1024 + 1

private const val EMPTY_HINT =
    "No networks yet. Add your router's WireGuard network to reach hosts at home or at work " +
        "from anywhere. It runs inside OpnTerm only; the rest of the phone is not affected."

/** This device's name in the router's peer list. */
private fun deviceLabel(): String = Build.MODEL.ifBlank { "Android" }

private fun toneColour(tone: NetworkTone) = when (tone) {
    NetworkTone.UP -> Connected
    NetworkTone.BUSY -> Connecting
    NetworkTone.STOPPED -> ClosedGrey
    NetworkTone.FAILED -> Color(0xFFE5484D)
}

/** Settings > Networks, as on the desktop: the list, Add, and the workspace default. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NetworksScreen(state: AppState) {
    val networks by state.networks.collectAsStateWithLifecycle()
    val workspace by state.workspaceNetwork.collectAsStateWithLifecycle()
    val error by state.error.collectAsStateWithLifecycle()
    // Saveable, so an open dialog survives Android recreating the activity.
    var adding by rememberSaveable { mutableStateOf(false) }
    var device by rememberSaveable { mutableStateOf<String?>(null) }
    var testing by remember { mutableStateOf<NetworkInfo?>(null) }
    var deleting by remember { mutableStateOf<NetworkInfo?>(null) }
    // The sheet opens by itself once for a network this device has no key for.
    var offered by rememberSaveable { mutableStateOf(setOf<String>()) }
    BackHandler { state.go(state.networksBack) }
    // Status and "last handshake" move on by themselves.
    LaunchedEffect(Unit) {
        while (true) {
            state.reloadNetworks()
            delay(1000)
        }
    }
    LaunchedEffect(networks) {
        val keyless = networks.firstOrNull { !it.hasKey && it.id !in offered }
        if (keyless != null && device == null && !adding) {
            offered = offered + keyless.id
            device = keyless.id
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Networks") },
                navigationIcon = {
                    IconButton(onClick = { state.go(state.networksBack) }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
                },
            )
        },
        floatingActionButton = {
            ExtendedFloatingActionButton(
                onClick = { adding = true },
                icon = { Icon(Icons.Filled.Add, null) },
                text = { Text("Add network") },
            )
        },
    ) { pad ->
        LazyColumn(Modifier.fillMaxSize().padding(pad), contentPadding = PaddingValues(bottom = 88.dp)) {
            error?.let { item { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp)) } }
            if (networks.isEmpty()) {
                item { Text(EMPTY_HINT, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(24.dp)) }
            } else {
                item { WorkspaceDefault(networks, workspace) { state.setWorkspaceNetwork(it) } }
            }
            items(networks, key = { it.id }) { n ->
                NetworkCard(
                    n,
                    onUse = { state.setNetworkUse(n.id, it) },
                    onDevice = { device = n.id },
                    onTest = { testing = n },
                    onStop = { state.stopNetwork(n.id) },
                    onDelete = { deleting = n },
                )
            }
        }
    }

    if (adding) {
        AddNetworkDialog(state, onDismiss = { adding = false }) { added ->
            adding = false
            if (added.madeKey) {
                offered = offered + added.id
                device = added.id
            }
        }
    }
    device?.let { id -> DeviceDialog(state, id) { device = null } }
    testing?.let { n -> TestDialog(state, n) { testing = null } }
    deleting?.let { n ->
        AlertDialog(
            onDismissRequest = { deleting = null },
            title = { Text("Delete ${n.name}?") },
            text = { Text(n.deleteText) },
            confirmButton = {
                TextButton(onClick = { state.deleteNetwork(n.id); deleting = null }) { Text("Delete") }
            },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun WorkspaceDefault(networks: List<NetworkInfo>, current: NetworkChoice, onChoose: (NetworkChoice) -> Unit) {
    val choices = listOf<Pair<String, NetworkChoice>>("None" to NetworkChoice.Direct) +
        networks.map { it.name to NetworkChoice.Through(it.id) }
    val label = choices.firstOrNull { it.second == current }?.first ?: "a deleted network"
    Column(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text("Workspace default", style = MaterialTheme.typography.titleSmall)
        Picker(label, choices, onChoose)
        Text(
            "Hosts and folders set to Inherit use this.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** A dropdown button: `label` shown, `choices` offered. */
@Composable
fun <T> Picker(label: String, choices: List<Pair<String, T>>, onChoose: (T) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        OutlinedButton(onClick = { open = true }, modifier = Modifier.fillMaxWidth()) {
            Text(label, modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
            Icon(Icons.Filled.ExpandMore, null)
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            choices.forEach { (text, value) ->
                DropdownMenuItem(text = { Text(text) }, onClick = { open = false; onChoose(value) })
            }
        }
    }
}

@Composable
private fun NetworkCard(
    n: NetworkInfo,
    onUse: (String) -> Unit,
    onDevice: () -> Unit,
    onTest: () -> Unit,
    onStop: () -> Unit,
    onDelete: () -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    val uses = remember { networkUseChoices() }
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerHigh),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                StatusDot(toneColour(n.tone))
                Column(Modifier.weight(1f)) {
                    Text(n.name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(
                        n.endpoint,
                        fontFamily = FontFamily.Monospace,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Box {
                    IconButton(onClick = { menu = true }) { Icon(Icons.Filled.MoreVert, "More") }
                    DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                        DropdownMenuItem(text = { Text("Add this device to your router") }, onClick = { menu = false; onDevice() })
                        if (n.running) DropdownMenuItem(text = { Text("Stop") }, onClick = { menu = false; onStop() })
                        DropdownMenuItem(text = { Text("Delete") }, onClick = { menu = false; onDelete() })
                    }
                }
            }
            Text(
                n.status,
                style = MaterialTheme.typography.bodySmall,
                color = if (n.tone == NetworkTone.FAILED) toneColour(n.tone) else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (!n.hasKey) {
                Text(
                    "This device has no key for this network yet, so hosts set to it cannot connect.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
                OutlinedButton(onClick = onDevice) { Text("Add this device") }
            }
            Text("Use this network", style = MaterialTheme.typography.labelMedium)
            SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                uses.forEachIndexed { i, c ->
                    SegmentedButton(
                        selected = n.useWhen == c.value,
                        onClick = { if (n.useWhen != c.value) onUse(c.value) },
                        shape = SegmentedButtonDefaults.itemShape(i, uses.size),
                    ) { Text(c.label) }
                }
            }
            uses.firstOrNull { it.value == n.useWhen }?.let {
                Text(it.detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    n.usedBy?.let { "Used by $it" } ?: "Not used by any host yet",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f),
                )
                TextButton(onClick = onTest) { Text("Test") }
            }
        }
    }
}

/** Reads a picked file as text, at most [MAX_CONF_BYTES]. */
private fun readText(context: android.content.Context, uri: Uri): String {
    val stream = context.contentResolver.openInputStream(uri) ?: error("The file cannot be opened")
    return stream.use { s ->
        val buf = ByteArray(MAX_CONF_BYTES)
        var n = 0
        while (n < buf.size) {
            val r = s.read(buf, n, buf.size - n)
            if (r < 0) break
            n += r
        }
        String(buf, 0, n, Charsets.UTF_8)
    }
}

/** "Add network": import a `.conf` (file, QR code or pasted) or create one from the router's details. */
@Composable
private fun AddNetworkDialog(
    state: AppState,
    onDismiss: () -> Unit,
    onAdded: (uniffi.opnterm_mobile.AddedNetwork) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val error by state.error.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { state.clearError() }
    var create by rememberSaveable { mutableStateOf(false) }
    var name by rememberSaveable { mutableStateOf("") }
    // The `.conf` may hold this device's private key: never saved state.
    var text by remember { mutableStateOf("") }
    var preview by remember { mutableStateOf<Result<ConfPreview>?>(null) }
    var problem by remember { mutableStateOf<String?>(null) }
    var endpoint by rememberSaveable { mutableStateOf("") }
    var publicKey by rememberSaveable { mutableStateOf("") }
    var addresses by rememberSaveable { mutableStateOf("") }
    var allowedIps by rememberSaveable { mutableStateOf("") }
    var dns by rememberSaveable { mutableStateOf("") }

    fun load(t: String) {
        text = t
        problem = null
        scope.launch {
            preview = if (t.isBlank()) null else withContext(Dispatchers.Default) { runCatching { previewNetworkConf(t) } }
        }
    }

    val pickFile = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            scope.launch {
                try {
                    load(withContext(Dispatchers.IO) { readText(context, uri) })
                } catch (e: Exception) {
                    problem = e.message ?: e.toString()
                }
            }
        }
    }
    val scan = rememberLauncherForActivityResult(ScanContract()) { result ->
        result.contents?.let { load(it) }
    }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Add network") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                    listOf(false to "Import .conf", true to "Create new").forEachIndexed { i, (value, label) ->
                        SegmentedButton(
                            selected = create == value,
                            onClick = { create = value; problem = null },
                            shape = SegmentedButtonDefaults.itemShape(i, 2),
                        ) { Text(label) }
                    }
                }
                OutlinedTextField(
                    name, { name = it }, label = { Text("Name") }, placeholder = { Text("Home") },
                    singleLine = true, modifier = Modifier.fillMaxWidth(),
                )
                if (!create) {
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedButton(onClick = { pickFile.launch(arrayOf("*/*")) }) { Text("Choose file") }
                        OutlinedButton(onClick = {
                            scan.launch(
                                ScanOptions()
                                    .setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                                    .setPrompt("Scan the WireGuard QR code from your router")
                                    .setBeepEnabled(false)
                                    .setOrientationLocked(false),
                            )
                        }) { Text("Scan QR code") }
                    }
                    OutlinedTextField(
                        text, { load(it) },
                        label = { Text("Or paste the file") },
                        textStyle = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        minLines = 3, maxLines = 8,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    when (val p = preview) {
                        null -> Text(
                            "From your router's WireGuard page: a .conf file, or its QR code.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        else -> p.fold(
                            onSuccess = { c -> ConfSummary(c) },
                            onFailure = { e -> Text(e.message ?: e.toString(), color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) },
                        )
                    }
                } else {
                    Text(
                        "From your router's WireGuard setup page. This device makes its own key; " +
                            "the next step shows what to add on the router.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    MonoField(endpoint, { endpoint = it }, "Router address", "vpn.example.net:51820")
                    MonoField(publicKey, { publicKey = it }, "Router public key", "base64, 44 characters")
                    MonoField(addresses, { addresses = it }, "This device's address", "10.8.0.2/32")
                    MonoField(allowedIps, { allowedIps = it }, "Reaches", "192.168.1.0/24")
                    MonoField(dns, { dns = it }, "DNS (optional)", "192.168.1.1")
                }
                (problem ?: error)?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
            }
        },
        confirmButton = {
            TextButton(onClick = {
                problem = null
                if (create) {
                    state.createNetwork(name, NetworkFormInput(endpoint, publicKey, addresses, allowedIps, dns), onAdded)
                } else if (text.isBlank()) {
                    problem = "Choose a .conf file, scan its QR code, or paste its text."
                } else {
                    state.importNetwork(name, text, onAdded)
                }
            }) { Text("Add") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

@Composable
private fun MonoField(value: String, onChange: (String) -> Unit, label: String, placeholder: String) {
    OutlinedTextField(
        value, onChange,
        label = { Text(label) },
        placeholder = { Text(placeholder) },
        singleLine = true,
        textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
        modifier = Modifier.fillMaxWidth(),
    )
}

@Composable
private fun ConfSummary(c: ConfPreview) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val small = MaterialTheme.typography.bodySmall
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text("Endpoint ${c.endpoint} · reaches ${c.reaches}", style = small, color = muted)
        Text(
            if (c.hasPrivateKey) {
                "This device uses the key in the file; it stays on this device."
            } else {
                "The file has no private key: OpnTerm makes one for this device, then shows what to add on your router."
            },
            style = small,
            color = muted,
        )
        c.ignored.forEach { Text(it, style = small, color = muted) }
    }
}

/** "Add this device to your router": public key, address, the [Peer] block and its QR code. */
@Composable
private fun DeviceDialog(state: AppState, id: String, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val error by state.error.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { state.clearError() }
    // Kept out of saved state: the block may hold the preshared key.
    var address by remember { mutableStateOf("") }
    var sheet by remember { mutableStateOf<DeviceSheet?>(null) }
    var problem by remember { mutableStateOf<String?>(null) }
    var copied by remember { mutableStateOf(false) }
    LaunchedEffect(address) {
        try {
            sheet = withContext(Dispatchers.Default) { state.core.deviceSheet(id, address, deviceLabel()) }
        } catch (e: Exception) {
            problem = e.message ?: e.toString()
        }
    }
    val s = sheet
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Add this device to your router") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (s == null) {
                    problem?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                    return@Column
                }
                Text(
                    "Add this peer to the WireGuard server on your router (${s.endpoint}). Until it is there, " +
                        "connections through “${s.networkName}” get no handshake.",
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Labelled("This device's public key") { Mono(s.publicKey) }
                if (s.saved) {
                    Labelled("This device's address") { Mono(s.addresses) }
                } else {
                    MonoField(address, { address = it; copied = false }, "This device's address", s.addressHint)
                    Text(
                        "The address your router gives this device in the tunnel. Each device needs its own: " +
                            "${s.networkAddresses} belongs to the device that set the network up.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    s.addressError?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
                }
                val block = s.peerBlock
                if (block != null) {
                    Labelled("[Peer] block for the router") {
                        Box(
                            Modifier.fillMaxWidth()
                                .background(MaterialTheme.colorScheme.surfaceVariant, RoundedCornerShape(6.dp))
                                .padding(10.dp),
                        ) { SelectionContainer { Text(block, fontFamily = FontFamily.Monospace, fontSize = 12.sp) } }
                    }
                    s.qr?.let { qr ->
                        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { QrImage(qr) }
                        Text(
                            "For a router app that scans a peer's settings.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedButton(onClick = {
                            val cm = context.getSystemService(ClipboardManager::class.java)
                            cm.setPrimaryClip(ClipData.newPlainText("WireGuard peer", block).apply {
                                description.extras = android.os.PersistableBundle().apply {
                                    putBoolean("android.content.extra.IS_SENSITIVE", true)
                                }
                            })
                            copied = true
                        }) { Text("Copy") }
                        if (copied) Text("Copied.", style = MaterialTheme.typography.bodySmall)
                    }
                } else if (!s.saved) {
                    Text(
                        "Enter the address to see the [Peer] block.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                (problem ?: error)?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
            }
        },
        confirmButton = {
            if (s == null || s.saved) {
                TextButton(onClick = onDismiss) { Text("Done") }
            } else {
                TextButton(onClick = {
                    problem = null
                    saveDevice(state, id, address, s.addressError, onDismiss) { problem = it }
                }) { Text("Save") }
            }
        },
        dismissButton = {
            if (s != null && !s.saved) TextButton(onClick = onDismiss) { Text("Later") }
        },
    )
}

/** Saves the device's key; `failed` gets the reason when the address is wrong. */
private fun saveDevice(
    state: AppState,
    id: String,
    address: String,
    addressError: String?,
    done: () -> Unit,
    failed: (String) -> Unit,
) {
    when {
        address.isBlank() -> failed("Enter the address your router gives this device, such as 10.8.0.3/32.")
        addressError != null -> failed(addressError)
        else -> state.saveDevice(id, address, done)
    }
}

@Composable
private fun Labelled(label: String, content: @Composable () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(label, style = MaterialTheme.typography.labelMedium)
        content()
    }
}

@Composable
private fun Mono(text: String) {
    SelectionContainer { Text(text, fontFamily = FontFamily.Monospace, fontSize = 13.sp) }
}

/** A QR code, dark modules on white with a quiet zone, so any scanner reads it. */
@Composable
private fun QrImage(qr: QrCode) {
    val width = qr.width.toInt()
    Canvas(Modifier.size(220.dp).background(Color.White).padding(12.dp)) {
        val cell = size.minDimension / width
        for (y in 0 until width) {
            for (x in 0 until width) {
                if (qr.modules[y * width + x]) {
                    drawRect(Color.Black, Offset(x * cell, y * cell), Size(cell + 0.5f, cell + 0.5f))
                }
            }
        }
    }
}

/** Test: the key, the handshake, then (with a host chosen) a connection through the network. */
@Composable
private fun TestDialog(state: AppState, n: NetworkInfo, onDismiss: () -> Unit) {
    var host by remember { mutableStateOf(n.hosts.firstOrNull()) }
    var steps by remember { mutableStateOf<List<TestStepInfo>?>(null) }
    var running by remember { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = { if (!running) onDismiss() },
        title = { Text("Test ${n.name}") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    "Makes the handshake with the router, then connects to a host through the network. " +
                        "The direct way is not tried here.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                val choices = listOf<Pair<String, uniffi.opnterm_mobile.NetworkHost?>>("Handshake only" to null) +
                    n.hosts.map { it.name to it }
                Picker(host?.name ?: "Handshake only", choices) { host = it; steps = null }
                if (running) Text("Testing…", style = MaterialTheme.typography.bodySmall)
                steps?.forEach { st ->
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                        StatusDot(if (st.ok) Connected else toneColour(NetworkTone.FAILED))
                        Column {
                            Text(st.what, style = MaterialTheme.typography.bodyMedium)
                            Text(
                                st.detail,
                                style = MaterialTheme.typography.bodySmall,
                                color = if (st.ok) MaterialTheme.colorScheme.onSurfaceVariant else toneColour(NetworkTone.FAILED),
                            )
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(enabled = !running, onClick = {
                running = true
                steps = null
                state.testNetwork(n.id, host?.id) { steps = it; running = false }
            }) { Text(if (steps == null) "Test" else "Test again") }
        },
        dismissButton = { TextButton(enabled = !running, onClick = onDismiss) { Text("Close") } },
    )
}
