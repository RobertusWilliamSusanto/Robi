package dev.robi.link.net

import dev.robi.link.crypto.LinkCrypto
import java.io.EOFException
import java.io.InputStream
import java.io.OutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.GeneralSecurityException

class LinkException(message: String, cause: Throwable? = null) : Exception(message, cause)

data class FrameHeader(val frameType: Int, val seq: Long, val payloadLen: Int)

data class AckPayload(val ackedSeq: Long, val transferId: Long, val status: Int)

data class FileMetaPayload(
    val transferId: Long,
    val filename: String,
    val sizeBytes: Long,
    val sha256Hex: String,
)

sealed class LinkFrame {
    data class ClipText(val text: String) : LinkFrame()
    data class FileMeta(val meta: FileMetaPayload) : LinkFrame()
    data class FileChunk(val transferId: Long, val data: ByteArray) : LinkFrame()
    data class Ack(val payload: AckPayload) : LinkFrame()
    data object ClipPull : LinkFrame()
    data object Ping : LinkFrame()
    data class Error(val code: Int, val message: String) : LinkFrame()
}

data class SessionKeys(val keyC2s: ByteArray, val keyS2c: ByteArray) {
    fun wipe() {
        keyC2s.fill(0)
        keyS2c.fill(0)
    }
}

object FileNameSanitizer {
    private const val MAX_BYTES = 128
    private val RESERVED = setOf(
        "CON", "PRN", "AUX", "NUL",
        "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
        "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    )
    private val FORBIDDEN_CHARS = setOf('/', '\\', ':', '*', '?', '"', '<', '>', '|')

    private fun isBidiOrControl(cp: Int): Boolean =
        cp <= 0x1F || cp == 0x7F || cp in 0x202A..0x202E || cp in 0x2066..0x2069 || cp == 0x200E || cp == 0x200F

    fun sanitize(raw: String): String {
        val utf8Len = raw.toByteArray(Charsets.UTF_8).size
        require(utf8Len in 1..MAX_BYTES) { "Invalid filename length" }
        require(raw != "." && !raw.contains("..") && !raw.endsWith('.') && !raw.endsWith(' ')) {
            "Unsafe filename pattern"
        }
        var i = 0
        while (i < raw.length) {
            val cp = raw.codePointAt(i)
            require(!isBidiOrControl(cp)) { "Forbidden control or BiDi character" }
            if (cp < 0x10000) {
                require(cp.toChar() !in FORBIDDEN_CHARS) { "Forbidden filename character" }
            }
            i += Character.charCount(cp)
        }
        val stem = raw.substringBefore('.').trimEnd().uppercase()
        require(stem !in RESERVED) { "Reserved device name" }
        return raw
    }
}

object LinkProtocol {
    const val FRAME_HEADER_LEN = 16
    const val TAG_LEN = 16
    const val HANDSHAKE_LEN = 70
    const val PROTOCOL_VERSION: Byte = 0x01
    const val MAX_CLIP_BYTES = 65_536
    const val MAX_FILE_META_BYTES = 4_096
    const val FILE_CHUNK_DATA_CAP = 65_536
    const val MAX_FILE_CHUNK_PAYLOAD = 65_544
    const val MAX_FILE_BYTES = 4_294_967_296L
    const val ACK_PAYLOAD_LEN = 18
    const val MAX_ERROR_MSG_BYTES = 256
    const val MAX_SESSION_FRAMES = 1L shl 32

    private val FRAME_MAGIC = byteArrayOf('R'.code.toByte(), 'L'.code.toByte())
    private val HANDSHAKE_MAGIC = byteArrayOf('R'.code.toByte(), 'B'.code.toByte(), 'L'.code.toByte(), '1'.code.toByte())
    private val CLIENT_HELLO_LABEL = "RobiLink.v1.ClientHello".toByteArray(Charsets.UTF_8)
    private val SERVER_HELLO_LABEL = "RobiLink.v1.ServerHello".toByteArray(Charsets.UTF_8)
    private val INFO_C2S = "RobiLink.v1.c2s".toByteArray(Charsets.UTF_8)
    private val INFO_S2C = "RobiLink.v1.s2c".toByteArray(Charsets.UTF_8)

    val DIR_C2S = byteArrayOf('C'.code.toByte(), '2'.code.toByte(), 'S'.code.toByte(), 0)
    val DIR_S2C = byteArrayOf('S'.code.toByte(), '2'.code.toByte(), 'C'.code.toByte(), 0)

    const val FRAME_CLIP_TEXT = 0x01
    const val FRAME_FILE_META = 0x02
    const val FRAME_FILE_CHUNK = 0x03
    const val FRAME_ACK = 0x04
    const val FRAME_CLIP_PULL = 0x05
    const val FRAME_PING = 0x06
    const val FRAME_ERROR = 0x07

    const val ACK_OK = 0x00
    const val ACK_ACCEPTED_READY = 0x01
    const val ACK_TRANSFER_COMPLETE = 0x02
    const val ACK_ERR_REJECTED = 0x10
    const val ACK_ERR_TOO_LARGE = 0x11
    const val ACK_ERR_HASH_MISMATCH = 0x12
    const val ACK_ERR_IO = 0x13
    const val ACK_ERR_BUSY = 0x14

    fun makeNonce(dir: ByteArray, seq: Long): ByteArray =
        ByteBuffer.allocate(12).order(ByteOrder.BIG_ENDIAN).put(dir, 0, 4).putLong(seq).array()

    fun buildHeader(frameType: Int, seq: Long, payloadLen: Int): ByteArray =
        ByteBuffer.allocate(FRAME_HEADER_LEN).order(ByteOrder.BIG_ENDIAN)
            .put(FRAME_MAGIC)
            .put(PROTOCOL_VERSION)
            .put(frameType.toByte())
            .putLong(seq)
            .putInt(payloadLen)
            .array()

    private fun validatePayloadLen(frameType: Int, lenLong: Long): Int {
        val ok = when (frameType) {
            FRAME_CLIP_TEXT -> lenLong in 1L..MAX_CLIP_BYTES.toLong()
            FRAME_FILE_META -> lenLong in 1L..MAX_FILE_META_BYTES.toLong()
            FRAME_FILE_CHUNK -> lenLong in 9L..MAX_FILE_CHUNK_PAYLOAD.toLong()
            FRAME_ACK -> lenLong == ACK_PAYLOAD_LEN.toLong()
            FRAME_CLIP_PULL, FRAME_PING -> lenLong == 0L
            FRAME_ERROR -> lenLong in 2L..(2 + MAX_ERROR_MSG_BYTES).toLong()
            else -> throw LinkException("Unknown frame type 0x${frameType.toString(16)}")
        }
        if (!ok) {
            throw LinkException("Frame payload exceeds limit: type=$frameType len=$lenLong")
        }
        return lenLong.toInt()
    }

    fun parseFrameHeader(hdr: ByteArray): FrameHeader {
        if (hdr.size != FRAME_HEADER_LEN) throw LinkException("Invalid header length")
        if (hdr[0] != FRAME_MAGIC[0] || hdr[1] != FRAME_MAGIC[1]) throw LinkException("Invalid frame magic")
        if (hdr[2] != PROTOCOL_VERSION) throw LinkException("Unsupported protocol version")
        val frameType = hdr[3].toInt() and 0xFF
        val bb = ByteBuffer.wrap(hdr, 4, 12).order(ByteOrder.BIG_ENDIAN)
        val seq = bb.long
        val payloadLenUnsigned = bb.int.toLong() and 0xFFFF_FFFFL
        val payloadLen = validatePayloadLen(frameType, payloadLenUnsigned)
        return FrameHeader(frameType, seq, payloadLen)
    }

    fun buildClientHello(psk: ByteArray, clientNonce: ByteArray): ByteArray {
        require(psk.size == 32 && clientNonce.size == 32) { "PSK and nonce must be 32 bytes" }
        val macInput = ByteArray(CLIENT_HELLO_LABEL.size + 6 + 32)
        var p = 0
        System.arraycopy(CLIENT_HELLO_LABEL, 0, macInput, p, CLIENT_HELLO_LABEL.size); p += CLIENT_HELLO_LABEL.size
        System.arraycopy(HANDSHAKE_MAGIC, 0, macInput, p, 4); p += 4
        macInput[p++] = PROTOCOL_VERSION
        macInput[p++] = 0x00
        System.arraycopy(clientNonce, 0, macInput, p, 32)
        val mac = LinkCrypto.hmacSha256(psk, macInput)

        val out = ByteArray(HANDSHAKE_LEN)
        System.arraycopy(HANDSHAKE_MAGIC, 0, out, 0, 4)
        out[4] = PROTOCOL_VERSION
        out[5] = 0x00
        System.arraycopy(clientNonce, 0, out, 6, 32)
        System.arraycopy(mac, 0, out, 38, 32)
        return out
    }

    fun verifyServerHello(psk: ByteArray, clientNonce: ByteArray, resp: ByteArray): SessionKeys {
        if (resp.size != HANDSHAKE_LEN) throw LinkException("Invalid server hello size")
        for (i in 0..3) {
            if (resp[i] != HANDSHAKE_MAGIC[i]) throw LinkException("Invalid handshake magic")
        }
        if (resp[4] != PROTOCOL_VERSION || resp[5] != 0x00.toByte()) {
            throw LinkException("Unsupported handshake version")
        }
        val serverNonce = resp.copyOfRange(6, 38)
        val receivedMac = resp.copyOfRange(38, 70)
        val macInput = ByteArray(SERVER_HELLO_LABEL.size + 64)
        System.arraycopy(SERVER_HELLO_LABEL, 0, macInput, 0, SERVER_HELLO_LABEL.size)
        System.arraycopy(clientNonce, 0, macInput, SERVER_HELLO_LABEL.size, 32)
        System.arraycopy(serverNonce, 0, macInput, SERVER_HELLO_LABEL.size + 32, 32)
        val expectedMac = LinkCrypto.hmacSha256(psk, macInput)
        if (!LinkCrypto.ctEq(receivedMac, expectedMac)) {
            throw LinkException("Server authentication failed")
        }
        val salt = ByteArray(64)
        System.arraycopy(clientNonce, 0, salt, 0, 32)
        System.arraycopy(serverNonce, 0, salt, 32, 32)
        val prk = LinkCrypto.hkdfExtract(salt, psk)
        return try {
            SessionKeys(
                keyC2s = LinkCrypto.hkdfExpand(prk, INFO_C2S, 32),
                keyS2c = LinkCrypto.hkdfExpand(prk, INFO_S2C, 32),
            )
        } finally {
            prk.fill(0)
        }
    }

    private fun jsonEscape(s: String): String = buildString(s.length + 2) {
        append('"')
        for (ch in s) {
            when (ch) {
                '"' -> append("\\\"")
                '\\' -> append("\\\\")
                else -> append(ch)
            }
        }
        append('"')
    }

    private fun validateFileMeta(meta: FileMetaPayload) {
        if (meta.sizeBytes !in 1L..MAX_FILE_BYTES) throw LinkException("File size out of bounds")
        if (meta.sha256Hex.length != 64 || meta.sha256Hex.any { !it.isDigit() && it !in 'a'..'f' && it !in 'A'..'F' }) {
            throw LinkException("Invalid sha256_hex")
        }
    }

    private fun extractJsonLong(json: String, key: String): Long {
        val m = Regex(""""$key"\s*:\s*(\d+)""").find(json)
            ?: throw LinkException("Missing numeric field $key")
        return m.groupValues[1].toLongOrNull() ?: throw LinkException("Invalid numeric field $key")
    }

    private fun extractJsonString(json: String, key: String): String {
        val idx = json.indexOf("\"$key\"")
        if (idx < 0) throw LinkException("Missing string field $key")
        val colon = json.indexOf(':', idx + key.length + 2)
        val startQuote = json.indexOf('"', colon + 1)
        if (colon < 0 || startQuote < 0) throw LinkException("Malformed string field $key")
        val sb = StringBuilder()
        var i = startQuote + 1
        while (i < json.length) {
            val ch = json[i]
            if (ch == '\\' && i + 1 < json.length) {
                val next = json[i + 1]
                when (next) {
                    '"' -> sb.append('"')
                    '\\' -> sb.append('\\')
                    'n' -> sb.append('\n')
                    'r' -> sb.append('\r')
                    't' -> sb.append('\t')
                    else -> sb.append(next)
                }
                i += 2
            } else if (ch == '"') {
                return sb.toString()
            } else {
                sb.append(ch)
                i += 1
            }
        }
        throw LinkException("Unterminated string field $key")
    }

    internal fun readExact(input: InputStream, buf: ByteArray) {
        var offset = 0
        while (offset < buf.size) {
            val n = input.read(buf, offset, buf.size - offset)
            if (n < 0) throw EOFException("Connection closed")
            offset += n
        }
    }

    internal fun encodePayload(frame: LinkFrame): Pair<Int, ByteArray> = when (frame) {
        is LinkFrame.ClipText -> {
            val bytes = frame.text.toByteArray(Charsets.UTF_8)
            if (bytes.isEmpty() || bytes.size > MAX_CLIP_BYTES) {
                throw LinkException("CLIP_TEXT size out of range")
            }
            FRAME_CLIP_TEXT to bytes
        }
        is LinkFrame.FileMeta -> {
            validateFileMeta(frame.meta)
            val json = """{"transfer_id":${frame.meta.transferId},"filename":${jsonEscape(frame.meta.filename)},"size_bytes":${frame.meta.sizeBytes},"sha256_hex":${jsonEscape(frame.meta.sha256Hex)}}"""
            val bytes = json.toByteArray(Charsets.UTF_8)
            if (bytes.size > MAX_FILE_META_BYTES) throw LinkException("FILE_META too large")
            FRAME_FILE_META to bytes
        }
        is LinkFrame.FileChunk -> {
            if (frame.data.isEmpty() || frame.data.size > FILE_CHUNK_DATA_CAP) {
                throw LinkException("FILE_CHUNK size out of range")
            }
            val out = ByteArray(8 + frame.data.size)
            ByteBuffer.wrap(out, 0, 8).order(ByteOrder.BIG_ENDIAN).putLong(frame.transferId)
            System.arraycopy(frame.data, 0, out, 8, frame.data.size)
            FRAME_FILE_CHUNK to out
        }
        is LinkFrame.Ack -> {
            val bb = ByteBuffer.allocate(ACK_PAYLOAD_LEN).order(ByteOrder.BIG_ENDIAN)
                .putLong(frame.payload.ackedSeq)
                .putLong(frame.payload.transferId)
                .put(frame.payload.status.toByte())
                .put(0)
            FRAME_ACK to bb.array()
        }
        LinkFrame.ClipPull -> FRAME_CLIP_PULL to ByteArray(0)
        LinkFrame.Ping -> FRAME_PING to ByteArray(0)
        is LinkFrame.Error -> {
            val msg = frame.message.toByteArray(Charsets.UTF_8)
            if (msg.size > MAX_ERROR_MSG_BYTES) throw LinkException("ERROR message too long")
            val bb = ByteBuffer.allocate(2 + msg.size).order(ByteOrder.BIG_ENDIAN)
                .putShort(frame.code.toShort())
                .put(msg)
            FRAME_ERROR to bb.array()
        }
    }

    internal fun decodePayload(frameType: Int, payload: ByteArray): LinkFrame = when (frameType) {
        FRAME_CLIP_TEXT -> LinkFrame.ClipText(String(payload, Charsets.UTF_8))
        FRAME_FILE_META -> {
            val json = String(payload, Charsets.UTF_8)
            val meta = FileMetaPayload(
                transferId = extractJsonLong(json, "transfer_id"),
                filename = extractJsonString(json, "filename"),
                sizeBytes = extractJsonLong(json, "size_bytes"),
                sha256Hex = extractJsonString(json, "sha256_hex"),
            )
            validateFileMeta(meta)
            LinkFrame.FileMeta(meta)
        }
        FRAME_FILE_CHUNK -> {
            if (payload.size < 9 || payload.size > MAX_FILE_CHUNK_PAYLOAD) {
                throw LinkException("Invalid FILE_CHUNK size")
            }
            val id = ByteBuffer.wrap(payload, 0, 8).order(ByteOrder.BIG_ENDIAN).long
            LinkFrame.FileChunk(id, payload.copyOfRange(8, payload.size))
        }
        FRAME_ACK -> {
            val bb = ByteBuffer.wrap(payload).order(ByteOrder.BIG_ENDIAN)
            val ackedSeq = bb.long
            val transferId = bb.long
            val status = bb.get().toInt() and 0xFF
            LinkFrame.Ack(AckPayload(ackedSeq, transferId, status))
        }
        FRAME_CLIP_PULL -> LinkFrame.ClipPull
        FRAME_PING -> LinkFrame.Ping
        FRAME_ERROR -> {
            val bb = ByteBuffer.wrap(payload).order(ByteOrder.BIG_ENDIAN)
            val code = bb.short.toInt() and 0xFFFF
            val msg = String(payload, 2, payload.size - 2, Charsets.UTF_8)
            LinkFrame.Error(code, msg)
        }
        else -> throw LinkException("Unsupported frame type $frameType")
    }
}

class TxChannel(
    private val output: OutputStream,
    private val key: ByteArray,
    private val dir: ByteArray,
    initialSeq: Long = 0L,
) {
    var seq: Long = initialSeq

    fun writeFrame(frame: LinkFrame): Long {
        if (seq >= LinkProtocol.MAX_SESSION_FRAMES) {
            throw LinkException("Session frame limit reached")
        }
        val (frameType, plaintext) = LinkProtocol.encodePayload(frame)
        val header = LinkProtocol.buildHeader(frameType, seq, plaintext.size)
        val nonce = LinkProtocol.makeNonce(dir, seq)
        val ct = LinkCrypto.aeadEncrypt(key, nonce, header, plaintext)
        output.write(header)
        output.write(ct)
        output.flush()
        val sentSeq = seq
        seq += 1L
        return sentSeq
    }
}

class RxChannel(
    private val input: InputStream,
    private val key: ByteArray,
    private val dir: ByteArray,
    initialSeq: Long = 0L,
) {
    var expectedSeq: Long = initialSeq

    fun readFrame(): Pair<Long, LinkFrame> {
        if (expectedSeq >= LinkProtocol.MAX_SESSION_FRAMES) {
            throw LinkException("Session frame limit reached")
        }
        val header = ByteArray(LinkProtocol.FRAME_HEADER_LEN)
        LinkProtocol.readExact(input, header)
        val parsed = LinkProtocol.parseFrameHeader(header)
        if (parsed.seq != expectedSeq) {
            throw LinkException("Sequence mismatch / replay detected")
        }
        val ct = ByteArray(parsed.payloadLen + LinkProtocol.TAG_LEN)
        LinkProtocol.readExact(input, ct)
        val nonce = LinkProtocol.makeNonce(dir, parsed.seq)
        val plaintext = try {
            LinkCrypto.aeadDecrypt(key, nonce, header, ct)
        } catch (e: GeneralSecurityException) {
            throw LinkException("Frame authentication failed", e)
        }
        val frame = LinkProtocol.decodePayload(parsed.frameType, plaintext)
        expectedSeq += 1L
        return parsed.seq to frame
    }
}
