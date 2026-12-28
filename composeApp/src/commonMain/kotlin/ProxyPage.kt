import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.MutableTransitionState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.serialization.json.*
import top.yukonga.miuix.kmp.basic.*
import top.yukonga.miuix.kmp.icon.MiuixIcons
import top.yukonga.miuix.kmp.icon.symbol.ConnectionSpeed
import top.yukonga.miuix.kmp.icon.symbol.ExpandMore1
import top.yukonga.miuix.kmp.symbol.toImageVector
import top.yukonga.miuix.kmp.theme.MiuixTheme

private fun latencyColor(text: String, fallback: Color): Color {
    if (text == "超时") return Color(0xFFE94634)
    val ms = text.removeSuffix(" ms").trim().toIntOrNull() ?: return fallback
    return when {
        ms <= 0 -> Color(0xFFE94634)
        ms < 120 -> Color(0xFF10B981)
        ms < 300 -> Color(0xFFF59E0B)
        else -> Color(0xFFE94634)
    }
}

@Composable
fun ProxyPage(app: ClashStore) {
    val s = app.state
    val groups = s.groups
    val sym = MiuixIcons.Symbol

    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        groups.forEach { (groupName, raw) ->
            key(groupName) {
                val info = raw.record()
                val members = info["all"].array().map { it.str() }
                val now = info.text("now")
                val type = info.text("type")
                val selectable = type.equals("Selector", ignoreCase = true) || type.equals("select", ignoreCase = true)
                val isOpen = app.expandedGroups[groupName] == true
                val visibleState = remember { MutableTransitionState(isOpen) }
                if (visibleState.targetState != isOpen) {
                    visibleState.targetState = isOpen
                }
                val arrowAngle by animateFloatAsState(if (isOpen) 180f else 0f)

                AdaptiveCard(Modifier.fillMaxWidth()) {
                    BasicComponent(
                        title = groupName,
                        summary = now.ifBlank { "未选择" },
                        onClick = { app.toggleGroupExpanded(groupName) },
                        endActions = {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(2.dp)
                            ) {
                                IconButton(
                                    onClick = {
                                        val targets = members.filter { m ->
                                            m != "DIRECT" && m != "REJECT" && s.proxies[m].record()["all"] == null
                                        }
                                        app.testGroup(targets)
                                    },
                                    enabled = !app.busy
                                ) {
                                    Icon(
                                        imageVector = sym.ConnectionSpeed.toImageVector(),
                                        contentDescription = "测速",
                                        modifier = Modifier.size(20.dp)
                                    )
                                }
                                Box(
                                    modifier = Modifier.size(32.dp),
                                    contentAlignment = Alignment.Center
                                ) {
                                    Icon(
                                        imageVector = sym.ExpandMore1.toImageVector(),
                                        contentDescription = if (isOpen) "收起" else "展开",
                                        modifier = Modifier.size(18.dp).rotate(arrowAngle),
                                        tint = MiuixTheme.colorScheme.onSurfaceVariantActions
                                    )
                                }
                            }
                        }
                    )

                    AnimatedVisibility(visibleState = visibleState) {
                        Column(Modifier.fillMaxWidth()) {
                            HorizontalDivider()
                            BoxWithConstraints(Modifier.fillMaxWidth().padding(12.dp)) {
                                val cols = when {
                                    maxWidth >= 640.dp -> 3
                                    maxWidth >= 380.dp -> 2
                                    else -> 1
                                }
                                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                    members.chunked(cols).forEach { rowItems ->
                                        Row(
                                            modifier = Modifier.fillMaxWidth(),
                                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                                        ) {
                                            rowItems.forEach { member ->
                                                val selected = member == now
                                                val nodeInfo = s.proxies[member].record()
                                                val isSubGroup = nodeInfo["all"] != null
                                                val isDirect = member == "DIRECT" || member == "REJECT"
                                                val proto = when {
                                                    isSubGroup -> "策略组"
                                                    isDirect -> member
                                                    else -> nodeInfo.text("type").uppercase().ifBlank { "PROXY" }
                                                }
                                                val delayText = app.delays[member].orEmpty()

                                                Card(
                                                    modifier = Modifier.weight(1f),
                                                    cornerRadius = 12.dp,
                                                    insideMargin = PaddingValues(horizontal = 12.dp, vertical = 10.dp),
                                                    colors = CardDefaults.defaultColors(
                                                        color = if (selected) MiuixTheme.colorScheme.tertiaryContainer
                                                        else MiuixTheme.colorScheme.surface
                                                    ),
                                                    onClick = if (selectable) {
                                                        {
                                                            if (!selected && !app.busy) {
                                                                app.execute(
                                                                    "select_proxy",
                                                                    obj(
                                                                        "group" to JsonPrimitive(groupName),
                                                                        "name" to JsonPrimitive(member)
                                                                    )
                                                                )
                                                            }
                                                        }
                                                    } else null
                                                ) {
                                                    Text(
                                                        text = member,
                                                        style = MiuixTheme.textStyles.body2,
                                                        color = if (selected) MiuixTheme.colorScheme.onTertiaryContainer
                                                        else MiuixTheme.colorScheme.onSurfaceContainer,
                                                        maxLines = 1,
                                                        overflow = TextOverflow.Ellipsis
                                                    )
                                                    Spacer(Modifier.height(6.dp))
                                                    Row(
                                                        modifier = Modifier.fillMaxWidth(),
                                                        horizontalArrangement = Arrangement.SpaceBetween,
                                                        verticalAlignment = Alignment.CenterVertically
                                                    ) {
                                                        Text(
                                                            text = proto,
                                                            style = MiuixTheme.textStyles.footnote2,
                                                            color = if (selected) MiuixTheme.colorScheme.onTertiaryContainer.copy(alpha = 0.75f)
                                                            else MiuixTheme.colorScheme.onSurfaceVariantSummary,
                                                            maxLines = 1
                                                        )
                                                        if (!isSubGroup && !isDirect) {
                                                            Box(
                                                                modifier = Modifier
                                                                    .defaultMinSize(minWidth = 56.dp, minHeight = 20.dp)
                                                                    .clickable { app.testSingle(member) },
                                                                contentAlignment = Alignment.CenterEnd
                                                            ) {
                                                                if (delayText.isNotEmpty()) {
                                                                    Text(
                                                                        text = delayText,
                                                                        style = MiuixTheme.textStyles.footnote2,
                                                                        color = latencyColor(delayText, MiuixTheme.colorScheme.onSurfaceVariantSummary),
                                                                        maxLines = 1
                                                                    )
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                            repeat(cols - rowItems.size) {
                                                Spacer(Modifier.weight(1f))
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
