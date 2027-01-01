package org.skyrod.subverse

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.BatteryManager
import android.os.PowerManager
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.core.content.ContextCompat
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import org.skyrod.subverse.ffi.HostNetworkState
import org.skyrod.subverse.ffi.HostPowerState
import org.skyrod.subverse.ffi.NativeCalendarEventRecord
import org.skyrod.subverse.ffi.NativeContactRecord
import org.skyrod.subverse.ffi.NodeEvent
import org.skyrod.subverse.ffi.OsDataDomain
import org.skyrod.subverse.ffi.OsPermissionStatus
import org.skyrod.subverse.ffi.PlatformHost
import org.skyrod.subverse.ffi.SubverseNode
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

class AndroidPlatformHost(private val appContext: Context) : PlatformHost {

    private val connectivityManager =
        appContext.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
    private val batteryManager =
        appContext.getSystemService(Context.BATTERY_SERVICE) as BatteryManager
    private val powerManager =
        appContext.getSystemService(Context.POWER_SERVICE) as PowerManager
    private val wifiManager =
        appContext.applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager

    private var multicastLock: WifiManager.MulticastLock? = null
    private val secureRandom = SecureRandom()

    @Volatile
    var attachedNode: SubverseNode? = null

    val pimBridge = AndroidPimBridge(appContext) { attachedNode }

    private val _events = MutableSharedFlow<NodeEvent>(extraBufferCapacity = 32)
    val events: SharedFlow<NodeEvent> = _events

    private data class NetworkSignature(
        val state: HostNetworkState,
        val networkHandle: Long?,
        val linkIps: Set<String>
    )

    private val sigLock = Any()
    private var lastNetworkSig: NetworkSignature? = null
    private var lastPowerSig: Triple<String, Boolean, Boolean>? = null
    private var netDebounceJob: Job? = null
    private var powerReceiverRegistered = false

    private val _liveNetwork = MutableStateFlow(readCurrentNetwork())
    val liveNetwork: StateFlow<HostNetworkState> = _liveNetwork

    private val networkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) = pushNetUpdate()
        override fun onLost(network: Network) = pushNetUpdate()
        override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) = pushNetUpdate()
        override fun onLinkPropertiesChanged(network: Network, linkProperties: LinkProperties) = pushNetUpdate()
    }

    private val powerReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            pushPowerUpdate()
        }
    }

    fun startMonitoring() {
        synchronized(sigLock) {
            val initSig = readCurrentSignature()
            lastNetworkSig = initSig
            _liveNetwork.value = initSig.state
            val initPow = powerState()
            lastPowerSig = Triple(initPow.source, initPow.charging, initPow.saver)
        }
        runCatching {
            connectivityManager.registerDefaultNetworkCallback(networkCallback)
        }
        if (!powerReceiverRegistered) {
            runCatching {
                val filter = IntentFilter().apply {
                    addAction(Intent.ACTION_POWER_CONNECTED)
                    addAction(Intent.ACTION_POWER_DISCONNECTED)
                    addAction(PowerManager.ACTION_POWER_SAVE_MODE_CHANGED)
                    addAction(PowerManager.ACTION_DEVICE_IDLE_MODE_CHANGED)
                }
                ContextCompat.registerReceiver(
                    appContext,
                    powerReceiver,
                    filter,
                    ContextCompat.RECEIVER_NOT_EXPORTED
                )
                powerReceiverRegistered = true
            }
        }
    }

    private fun readCurrentSignature(): NetworkSignature {
        val net = connectivityManager.activeNetwork
        val state = readCurrentNetwork(net)
        val linkProps = net?.let { runCatching { connectivityManager.getLinkProperties(it) }.getOrNull() }
        val linkIps = linkProps?.linkAddresses
            ?.mapNotNull { la ->
                val addr = la.address ?: return@mapNotNull null
                if (addr.isAnyLocalAddress || addr.isLoopbackAddress || addr.isLinkLocalAddress || addr.isMulticastAddress) {
                    return@mapNotNull null
                }
                addr.hostAddress
            }
            ?.toSortedSet()
            ?: emptySet()
        return NetworkSignature(
            state = state,
            networkHandle = net?.networkHandle,
            linkIps = linkIps
        )
    }

    private fun pushNetUpdate() {
        val nextSig = readCurrentSignature()
        synchronized(sigLock) {
            if (nextSig == lastNetworkSig) {
                return
            }
            lastNetworkSig = nextSig
            _liveNetwork.value = nextSig.state
            netDebounceJob?.cancel()
            val delayMs = if (nextSig.state.online) 150L else 400L
            netDebounceJob = SubverseRuntime.ioScope.launch {
                delay(delayMs)
                attachedNode?.notifyNetworkChanged(nextSig.state)
            }
        }
    }

    private fun pushPowerUpdate() {
        val nextPower = powerState()
        val sig = Triple(nextPower.source, nextPower.charging, nextPower.saver)
        val changed = synchronized(sigLock) {
            if (sig == lastPowerSig) {
                false
            } else {
                lastPowerSig = sig
                true
            }
        }
        if (changed) {
            SubverseRuntime.ioScope.launch {
                attachedNode?.notifyPowerChanged(nextPower)
            }
        }
    }

    private fun readCurrentNetwork(net: Network? = connectivityManager.activeNetwork): HostNetworkState {
        val activeNet = net
            ?: return HostNetworkState(online = false, metered = false, saver = false, kind = null)
        val caps = connectivityManager.getNetworkCapabilities(activeNet)
            ?: return HostNetworkState(online = false, metered = false, saver = false, kind = null)

        val online = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
        val metered = !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
        val saver = connectivityManager.restrictBackgroundStatus ==
            ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED

        val kind = when {
            caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "cellular"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> "wired"
            online -> "other"
            else -> null
        }

        return HostNetworkState(online = online, metered = metered, saver = saver, kind = kind)
    }

    override fun networkState(): HostNetworkState = readCurrentNetwork()

    override fun powerState(): HostPowerState {
        val level = batteryManager.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY)
            .takeIf { it in 0..100 }
            ?.toLong()
        val batteryIntent = runCatching {
            appContext.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        }.getOrNull()
        val plugged = batteryIntent?.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) ?: 0
        val isPlugged = plugged != 0
        val charging = isPlugged || batteryManager.isCharging
        val saver = powerManager.isPowerSaveMode || powerManager.isDeviceIdleMode
        val src = if (charging || level == null) "ac" else "battery"
        return HostPowerState(source = src, level = level, charging = charging, saver = saver)
    }

    override fun osEntropy(numBytes: UInt): ByteArray {
        val count = numBytes.toInt().coerceAtLeast(0)
        if (count == 0) return ByteArray(0)
        val out = ByteArray(count)
        secureRandom.nextBytes(out)
        return out
    }

    override fun secureGet(key: String): ByteArray? {
        return runCatching {
            val prefs = appContext.getSharedPreferences("subverse_secure", Context.MODE_PRIVATE)
            val encoded = prefs.getString(key, null) ?: return null
            val combined = Base64.decode(encoded, Base64.NO_WRAP)
            if (combined.size < 13) return null
            val iv = combined.copyOfRange(0, 12)
            val ciphertext = combined.copyOfRange(12, combined.size)
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, getOrCreateMasterKey(), GCMParameterSpec(128, iv))
            cipher.doFinal(ciphertext)
        }.getOrNull()
    }

    override fun secureSet(key: String, value: ByteArray): Boolean {
        return runCatching {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, getOrCreateMasterKey())
            val iv = cipher.iv
            val ciphertext = cipher.doFinal(value)
            val combined = ByteArray(iv.size + ciphertext.size)
            System.arraycopy(iv, 0, combined, 0, iv.size)
            System.arraycopy(ciphertext, 0, combined, iv.size, ciphertext.size)
            val prefs = appContext.getSharedPreferences("subverse_secure", Context.MODE_PRIVATE)
            prefs.edit().putString(key, Base64.encodeToString(combined, Base64.NO_WRAP)).apply()
            true
        }.getOrDefault(false)
    }

    override fun setMulticastLock(enabled: Boolean) {
        runCatching {
            if (enabled) {
                if (multicastLock == null) {
                    multicastLock = wifiManager.createMulticastLock("subverse_libp2p_mdns").apply {
                        setReferenceCounted(false)
                    }
                }
                if (multicastLock?.isHeld == false) {
                    multicastLock?.acquire()
                }
            } else {
                if (multicastLock?.isHeld == true) {
                    multicastLock?.release()
                }
            }
        }
    }

    override fun launchPaymentUri(uri: String): Boolean {
        return runCatching {
            val intent = Intent(Intent.ACTION_VIEW, Uri.parse(uri)).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            appContext.startActivity(intent)
            true
        }.getOrDefault(false)
    }

    override fun osPermissionStatus(domain: OsDataDomain): OsPermissionStatus =
        pimBridge.osPermissionStatus(domain)

    override fun ensureOsDomainStarted(domain: OsDataDomain): Boolean =
        pimBridge.ensureOsDomainStarted(domain)

    override fun stopOsDomain(domain: OsDataDomain) {
        pimBridge.stopOsDomain(domain)
    }

    override fun presentNativeAddContact(contact: NativeContactRecord): Boolean =
        pimBridge.presentNativeAddContact(contact)

    override fun presentNativeAddCalendarEvent(event: NativeCalendarEventRecord): Boolean =
        pimBridge.presentNativeAddCalendarEvent(event)

    override fun onEvent(event: NodeEvent) {
        _events.tryEmit(event)
    }

    private fun getOrCreateMasterKey(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        val alias = "subverse_keystore_aes"
        val existing = ks.getEntry(alias, null) as? KeyStore.SecretKeyEntry
        if (existing != null) return existing.secretKey

        val keyGen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        keyGen.init(
            KeyGenParameterSpec.Builder(
                alias,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build()
        )
        return keyGen.generateKey()
    }
}
