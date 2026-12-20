package rppg.checkin

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.util.Log
import java.net.Inet4Address

/**
 * Browses `_rppg._tcp.` (PROTOCOL.md 15.3) while the app is in the foreground and keeps the list
 * of hubs found. mDNS is only a hint: the pinned certificate decides who is trusted.
 * Callbacks arrive on NsdManager's threads; [onChange] is called after each change on one of them.
 */
@Suppress("DEPRECATION")
class HubDiscovery(context: Context, private val onChange: (List<FoundHub>) -> Unit) {
    private val nsd = context.applicationContext.getSystemService(Context.NSD_SERVICE) as NsdManager
    private val lock = (context.applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager)
        .createMulticastLock("rppg-mdns").apply { setReferenceCounted(false) }

    private val found = LinkedHashMap<String, FoundHub>()
    private val queue = ArrayDeque<NsdServiceInfo>()
    private var resolving = false
    private var listener: NsdManager.DiscoveryListener? = null

    val hubs: List<FoundHub> get() = synchronized(found) { found.values.toList() }

    @Synchronized
    fun start() {
        if (listener != null) return
        runCatching { lock.acquire() }
        val l = object : NsdManager.DiscoveryListener {
            override fun onDiscoveryStarted(serviceType: String) {}

            override fun onServiceFound(service: NsdServiceInfo) {
                synchronized(queue) { queue.addLast(service) }
                resolveNext()
            }

            override fun onServiceLost(service: NsdServiceInfo) {
                val removed = synchronized(found) { found.remove(service.serviceName) != null }
                if (removed) onChange(hubs)
            }

            override fun onDiscoveryStopped(serviceType: String) {}

            override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) {
                Log.w(TAG, "mDNS discovery failed to start: $errorCode")
            }

            override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) {}
        }
        listener = l
        runCatching { nsd.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, l) }
            .onFailure { Log.w(TAG, "mDNS discovery: ${it.message}") }
    }

    @Synchronized
    fun stop() {
        listener?.let { runCatching { nsd.stopServiceDiscovery(it) } }
        listener = null
        runCatching { if (lock.isHeld) lock.release() }
        synchronized(found) { found.clear() }
        synchronized(queue) { queue.clear() }
    }

    /** NsdManager resolves one service at a time (older Android answers FAILURE_ALREADY_ACTIVE otherwise). */
    private fun resolveNext() {
        val next = synchronized(queue) {
            if (resolving || queue.isEmpty()) return
            resolving = true
            queue.removeFirst()
        }
        val done = {
            synchronized(queue) { resolving = false }
            resolveNext()
        }
        try {
            nsd.resolveService(
                next,
                object : NsdManager.ResolveListener {
                    override fun onResolveFailed(serviceInfo: NsdServiceInfo, errorCode: Int) {
                        Log.w(TAG, "resolve ${serviceInfo.serviceName} failed: $errorCode")
                        done()
                    }

                    override fun onServiceResolved(serviceInfo: NsdServiceInfo) {
                        val host = serviceInfo.host
                        if (host is Inet4Address) {
                            val txt = serviceInfo.attributes
                            fun text(k: String) = txt[k]?.toString(Charsets.UTF_8) ?: ""
                            val hub = FoundHub(
                                name = serviceInfo.serviceName,
                                host = host.hostAddress ?: "",
                                port = serviceInfo.port,
                                id = text("id"),
                                pairOpen = text("pair") == "1",
                            )
                            if (hub.host.isNotEmpty() && hub.id.isNotEmpty()) {
                                synchronized(found) { found[hub.name] = hub }
                                onChange(hubs)
                            }
                        }
                        done()
                    }
                },
            )
        } catch (e: Exception) {
            Log.w(TAG, "resolve: ${e.message}")
            done()
        }
    }

    companion object {
        const val SERVICE_TYPE = "_rppg._tcp."
        const val TAG = "rppg.mdns"
    }
}
