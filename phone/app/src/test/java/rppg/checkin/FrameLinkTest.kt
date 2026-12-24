package rppg.checkin

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.ServerSocket
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

class FrameLinkTest {
    /** Answers every request with [status] and hands the request head to the test. */
    private fun fakeHub(server: ServerSocket, status: String, requests: LinkedBlockingQueue<String>) = thread(isDaemon = true) {
        runCatching {
            while (true) {
                server.accept().use { s ->
                    val input = s.getInputStream().bufferedReader()
                    val head = generateSequence { input.readLine()?.ifEmpty { null } }.joinToString("\n")
                    s.getOutputStream().apply {
                        write("HTTP/1.1 $status\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".toByteArray())
                        flush()
                    }
                    requests.put(head)
                }
            }
        }
    }

    @Test
    fun `a 426 marks the app outdated, sends the build header and does not retry quickly`() {
        ServerSocket(0).use { server ->
            val requests = LinkedBlockingQueue<String>()
            fakeHub(server, "426 Upgrade Required", requests)
            val states = LinkedBlockingQueue<String>()
            val link = FrameLink("ws://127.0.0.1:${server.localPort}/ingest", { states.put(it) }, buildHeader = "abc")
            link.start()
            val head = requests.poll(10, TimeUnit.SECONDS)!!
            assertTrue(head, head.lines().any { it.equals("$BUILD_HEADER: abc", ignoreCase = true) })
            assertEquals("connecting", states.poll(10, TimeUnit.SECONDS))
            assertEquals("disconnected: $OUTDATED_TEXT", states.poll(10, TimeUnit.SECONDS))
            assertTrue(link.outdated)
            assertNull("no fast back-off", requests.poll(3, TimeUnit.SECONDS))
            link.close()
        }
    }

    @Test
    fun `other refusals keep the fast back-off`() {
        ServerSocket(0).use { server ->
            val requests = LinkedBlockingQueue<String>()
            fakeHub(server, "503 Service Unavailable", requests)
            val link = FrameLink("ws://127.0.0.1:${server.localPort}/ingest", {})
            link.start()
            assertTrue(requests.poll(10, TimeUnit.SECONDS) != null)
            assertTrue("retried within seconds", requests.poll(3, TimeUnit.SECONDS) != null)
            assertFalse(link.outdated)
            link.close()
        }
    }

    @Test
    fun `the outdated retry is 30 seconds`() {
        assertEquals(30_000L, FrameLink.OUTDATED_RETRY_MS)
    }
}
