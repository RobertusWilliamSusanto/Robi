package dev.robi.link.net

import java.net.InetSocketAddress
import java.net.Socket
import java.security.SecureRandom

object LinkClient {
    private const val CONNECT_TIMEOUT_MS = 5_000
    private const val SESSION_TIMEOUT_MS = 10_000

    private fun <T> withAuthenticatedSession(
        cfg: PairingInfo,
        block: (TxChannel, RxChannel) -> T,
    ): T {
        if (!PairingUri.isRfc1918Ipv4(cfg.ip)) {
            throw LinkException("Rejected non-LAN IP: ${cfg.ip}")
        }
        val socket = Socket()
        var keys: SessionKeys? = null
        try {
            socket.connect(InetSocketAddress(cfg.ip, cfg.port), CONNECT_TIMEOUT_MS)
            socket.tcpNoDelay = true
            socket.soTimeout = SESSION_TIMEOUT_MS

            val cNonce = ByteArray(32)
            SecureRandom().nextBytes(cNonce)
            val hello = LinkProtocol.buildClientHello(cfg.psk, cNonce)
            val out = socket.getOutputStream()
            out.write(hello)
            out.flush()

            val inp = socket.getInputStream()
            val resp = ByteArray(LinkProtocol.HANDSHAKE_LEN)
            LinkProtocol.readExact(inp, resp)
            keys = LinkProtocol.verifyServerHello(cfg.psk, cNonce, resp)

            val tx = TxChannel(out, keys.keyC2s, LinkProtocol.DIR_C2S)
            val rx = RxChannel(inp, keys.keyS2c, LinkProtocol.DIR_S2C)
            return block(tx, rx)
        } finally {
            keys?.wipe()
            try {
                socket.close()
            } catch (_: Exception) {
            }
        }
    }

    fun verifyPairing(cfg: PairingInfo): Result<Unit> = runCatching {
        withAuthenticatedSession(cfg) { tx, rx ->
            val seq = tx.writeFrame(LinkFrame.Ping)
            val (_, reply) = rx.readFrame()
            if (reply !is LinkFrame.Ack || reply.payload.ackedSeq != seq || reply.payload.status != LinkProtocol.ACK_OK) {
                throw LinkException("Unexpected pairing ACK")
            }
        }
    }

    fun pushClipboard(cfg: PairingInfo, text: String): Result<Unit> = runCatching {
        require(text.isNotEmpty()) { "Clipboard is empty" }
        val bytes = text.toByteArray(Charsets.UTF_8)
        require(bytes.size <= LinkProtocol.MAX_CLIP_BYTES) { "Clipboard exceeds 64 KiB limit" }
        withAuthenticatedSession(cfg) { tx, rx ->
            val seq = tx.writeFrame(LinkFrame.ClipText(text))
            val (_, reply) = rx.readFrame()
            if (reply !is LinkFrame.Ack || reply.payload.ackedSeq != seq || reply.payload.status != LinkProtocol.ACK_OK) {
                throw LinkException("PC did not acknowledge clipboard push")
            }
        }
    }

    /** Returns null when PC staged clipboard is empty (ACK OK per CLIP_PULL contract). */
    fun pullClipboard(cfg: PairingInfo): Result<String?> = runCatching {
        withAuthenticatedSession(cfg) { tx, rx ->
            tx.writeFrame(LinkFrame.ClipPull)
            when (val reply = rx.readFrame().second) {
                is LinkFrame.ClipText -> reply.text
                is LinkFrame.Ack -> null
                is LinkFrame.Error -> throw LinkException(reply.message)
                else -> throw LinkException("Unexpected CLIP_PULL response")
            }
        }
    }
}
