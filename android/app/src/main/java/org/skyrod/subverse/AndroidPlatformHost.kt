package org.skyrod.subverse

import android.content.Context
import android.content.Intent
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
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import org.skyrod.subverse.ffi.HostNetworkState
import org.skyrod.subverse.ffi.HostPowerState
import org.skyrod.subverse.ffi.NodeEvent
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

    private val _events = MutableSharedFlow<NodeEvent>(extraBufferCapacity = 32)
    val events: SharedFlow<NodeEvent> = _events

    private val _liveNetwork = MutableStateFlow(readCurrentNetwork())
    val liveNetwork: StateFlow<HostNetworkState> = _liveNetwork

    private val networkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) = pushNetUpdate()
        override fun onLost(network: Network) = pushNetUpdate()
        override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) = pushNetUpdate()
        override fun onLinkPropertiesChanged(network: Network, linkProperties: LinkProperties) = pushNetUpdate()
    }

    fun startMonitoring() {
        runCatching {
            connectivityManager.registerDefaultNetworkCallback(networkCallback)
        }
    }

    fun stopMonitoring() {
        runCatching {
            connectivityManager.unregisterNetworkCallback(networkCallback)
        }
        setMulticastLock(false)
    }

    private fun pushNetUpdate() {
        val next = readCurrentNetwork()
        _liveNetwork.value = next
        attachedNode?.notifyNetworkChanged(next)
    }

    private fun readCurrentNetwork(): HostNetworkState {
        val net = connectivityManager.activeNetwork
            ?: return HostNetworkState(online = false, metered = false, saver = false, kind = null)
        val caps = connectivityManager.getNetworkCapabilities(net)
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
        val charging = batteryManager.isCharging
        val saver = powerManager.isPowerSaveMode
        val src = if (level != null) "battery" else "ac"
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
