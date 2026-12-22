package rppg.checkin

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.ServerSocket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread

class ControlLinkTest {
    /** Accepts one connection, answers CONNECT with "accepted" and swallows the rest. */
    private fun fakeBroker(server: ServerSocket) = thread(isDaemon = true) {
        runCatching {
            server.accept().use { s ->
                val input = s.getInputStream()
                input.read(ByteArray(1024))
                s.getOutputStream().apply { write(byteArrayOf(0x20, 2, 0, 0)); flush() }
                while (input.read(ByteArray(1024)) >= 0) Unit
            }
        }
    }

    private fun freePort() = ServerSocket(0).use { it.localPort }

    @Test
    fun `retries when the first connection fails`() {
        val port = freePort()
        val failed = CountDownLatch(1)
        val up = CountDownLatch(1)
        val link = ControlLink("tcp://127.0.0.1:$port", "", "", {}, { s ->
            if (s.startsWith("failed")) failed.countDown()
            if (s == "connected") up.countDown()
        })
        thread(isDaemon = true) { link.start() }
        assertTrue("the first try fails, nothing listens", failed.await(10, TimeUnit.SECONDS))
        ServerSocket(port).use { server ->
            fakeBroker(server)
            assertTrue("connected once the broker is there", up.await(15, TimeUnit.SECONDS))
        }
        link.close()
    }

    @Test
    fun `stops retrying once closed`() {
        val failures = AtomicInteger()
        val failed = CountDownLatch(1)
        val link = ControlLink("tcp://127.0.0.1:${freePort()}", "", "", {}, { s ->
            if (s.startsWith("failed")) {
                failures.incrementAndGet()
                failed.countDown()
            }
        })
        val t = thread(isDaemon = true) { link.start() }
        assertTrue(failed.await(10, TimeUnit.SECONDS))
        link.close()
        t.join(5_000)
        assertFalse("start() returned", t.isAlive)
        assertTrue(failures.get() == 1)
    }
}
