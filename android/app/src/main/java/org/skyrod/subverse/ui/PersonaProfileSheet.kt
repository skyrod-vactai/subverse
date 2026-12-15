package org.skyrod.subverse.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.skyrod.subverse.ffi.ParsedProfileDraft
import org.skyrod.subverse.ffi.PersonaProfilePatch
import org.skyrod.subverse.ffi.ProfileFieldItem
import org.skyrod.subverse.ffi.ProfileFieldKind
import org.skyrod.subverse.ffi.SubverseNode

enum class ProfileSheetMode {
    CreateNew,
    EditActive
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PersonaProfileSheet(
    node: SubverseNode,
    mode: ProfileSheetMode,
    initialDraft: ParsedProfileDraft?,
    initialAvatarGlyph: String,
    onDismiss: () -> Unit,
    onSaved: (String) -> Unit
) {
    val scope = rememberCoroutineScope()
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    var displayName by remember(mode, initialDraft) {
        mutableStateOf(if (mode == ProfileSheetMode.EditActive) initialDraft?.displayName.orEmpty() else "")
    }
    var avatarGlyph by remember(mode, initialAvatarGlyph) {
        mutableStateOf(initialAvatarGlyph.ifBlank { "🙂" })
    }
    var bio by remember(mode, initialDraft) {
        mutableStateOf(if (mode == ProfileSheetMode.EditActive) initialDraft?.bio.orEmpty() else "")
    }
    var shippingAddress by remember(mode, initialDraft) {
        mutableStateOf(initialDraft?.privateShippingAddress.orEmpty())
    }
    val fields = remember(mode, initialDraft) {
        mutableStateListOf<ProfileFieldItem>().apply {
            val base = if (mode == ProfileSheetMode.EditActive && initialDraft != null) {
                initialDraft.fields
            } else {
                listOf(
                    ProfileFieldItem(ProfileFieldKind.PHONE, "Phone", "", false),
                    ProfileFieldItem(ProfileFieldKind.EMAIL, "Email", "", false),
                    ProfileFieldItem(ProfileFieldKind.ORGANIZATION, "Organization", "", false),
                    ProfileFieldItem(ProfileFieldKind.ADDRESS, "Address", "", false)
                )
            }
            addAll(base)
        }
    }
    var saving by remember { mutableStateOf(false) }
    var errorMsg by remember { mutableStateOf<String?>(null) }

    ModalBottomSheet(
        onDismissRequest = { if (!saving) onDismiss() },
        sheetState = sheetState
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Text(
                text = if (mode == ProfileSheetMode.CreateNew) {
                    "New Named Persona"
                } else {
                    "Edit Public Profile"
                },
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.Bold
            )
            Text(
                text = if (mode == ProfileSheetMode.CreateNew) {
                    "Creates a new cryptographically isolated identity under your root vault. Checked fields are published to this persona's public profile stream."
                } else {
                    "Updates and seals this persona's public profile stream. Only fields toggled Public are shared."
                },
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                OutlinedTextField(
                    value = avatarGlyph,
                    onValueChange = { if (it.length <= 4) avatarGlyph = it },
                    label = { Text("Icon") },
                    singleLine = true,
                    modifier = Modifier.width(72.dp)
                )
                OutlinedTextField(
                    value = displayName,
                    onValueChange = { displayName = it },
                    label = { Text("Display Name") },
                    singleLine = true,
                    modifier = Modifier.weight(1f)
                )
            }

            OutlinedTextField(
                value = bio,
                onValueChange = { bio = it },
                label = { Text("Bio (Public)") },
                minLines = 2,
                maxLines = 4,
                modifier = Modifier.fillMaxWidth()
            )

            HorizontalDivider()
            Text(
                text = "Profile Fields",
                style = MaterialTheme.typography.labelLarge,
                fontWeight = FontWeight.SemiBold
            )

            fields.forEachIndexed { idx, field ->
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    OutlinedTextField(
                        value = field.value,
                        onValueChange = { newVal ->
                            fields[idx] = field.copy(
                                value = newVal,
                                publishPublic = if (newVal.isBlank()) false else field.publishPublic
                            )
                        },
                        label = { Text(field.label.ifBlank { field.kind.name }) },
                        singleLine = true,
                        modifier = Modifier.weight(1f)
                    )
                    Column(horizontalAlignment = Alignment.CenterHorizontally) {
                        Text(
                            text = "Public",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                        Switch(
                            checked = field.publishPublic,
                            enabled = field.value.isNotBlank(),
                            onCheckedChange = { checked ->
                                fields[idx] = field.copy(publishPublic = checked)
                            }
                        )
                    }
                }
            }

            OutlinedButton(
                onClick = {
                    fields.add(
                        ProfileFieldItem(
                            kind = ProfileFieldKind.EMAIL,
                            label = "Email ${fields.count { it.kind == ProfileFieldKind.EMAIL } + 1}",
                            value = "",
                            publishPublic = false
                        )
                    )
                },
                modifier = Modifier.fillMaxWidth()
            ) {
                Text("+ Add Field")
            }

            HorizontalDivider()
            OutlinedTextField(
                value = shippingAddress,
                onValueChange = { shippingAddress = it },
                label = { Text("Private Vault Shipping Address") },
                modifier = Modifier.fillMaxWidth()
            )

            if (!errorMsg.isNullOrBlank()) {
                Text(
                    text = errorMsg!!,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                verticalAlignment = Alignment.CenterVertically
            ) {
                TextButton(
                    enabled = !saving,
                    onClick = onDismiss
                ) {
                    Text("Cancel")
                }
                Button(
                    enabled = !saving && displayName.trim().isNotEmpty(),
                    onClick = {
                        val cleanName = displayName.trim()
                        val cleanGlyph = avatarGlyph.trim().ifEmpty { "🙂" }
                        val fieldSnapshot = fields.toList()
                        val bioText = bio.trim()
                        val shipText = shippingAddress.trim()
                        saving = true
                        errorMsg = null
                        scope.launch(Dispatchers.IO) {
                            if (mode == ProfileSheetMode.CreateNew) {
                                val createRes = node.createNamedPersonaAction(cleanName, cleanGlyph)
                                if (!createRes.ok) {
                                    withContext(Dispatchers.Main) {
                                        saving = false
                                        errorMsg = createRes.errorMessage ?: "Failed to create persona"
                                    }
                                    return@launch
                                }
                            }
                            val patch = PersonaProfilePatch(
                                displayName = cleanName,
                                avatarGlyph = cleanGlyph,
                                bio = bioText,
                                checkedFields = fieldSnapshot,
                                avatar = null,
                                clearAvatar = false,
                                privateShippingAddress = shipText
                            )
                            val patchRes = node.applyProfilePatch(patch)
                            withContext(Dispatchers.Main) {
                                saving = false
                                if (patchRes.ok) {
                                    onSaved(
                                        if (mode == ProfileSheetMode.CreateNew) {
                                            "Created persona '$cleanName'"
                                        } else {
                                            "Updated public profile for '$cleanName'"
                                        }
                                    )
                                } else {
                                    errorMsg = patchRes.errorMessage ?: "Failed to save profile"
                                }
                            }
                        }
                    }
                ) {
                    Text(
                        if (saving) {
                            "Saving…"
                        } else if (mode == ProfileSheetMode.CreateNew) {
                            "Create Persona"
                        } else {
                            "Save Profile"
                        }
                    )
                }
            }
        }
    }
}
