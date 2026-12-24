// QR Code encoder lokal ZELES Wallet — tanpa dependensi/CDN.
// Byte mode, error correction level M, versi 1-6 (cukup untuk alamat
// zel... 71 karakter: versi 5-M menampung 84 byte). Implementasi mengikuti
// spesifikasi QR (ISO/IEC 18004): Reed-Solomon di GF(256) primitif 0x11d,
// penempatan modul, format info BCH, dan pemilihan mask dengan penalti.

const EC_M = {
  // version: [ecCodewordsPerBlock, numBlocks, totalCodewords]
  1: [10, 1, 26],
  2: [16, 1, 44],
  3: [26, 1, 70],
  4: [18, 2, 100],
  5: [24, 2, 134],
  6: [16, 4, 172],
};
const ALIGNMENT = { 1: [], 2: [6, 18], 3: [6, 22], 4: [6, 26], 5: [6, 30], 6: [6, 34] };
const REMAINDER_BITS = { 1: 0, 2: 7, 3: 7, 4: 7, 5: 7, 6: 7 };

// --- GF(256) ---
const GF_EXP = new Uint8Array(512);
const GF_LOG = new Uint8Array(256);
{
  let x = 1;
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = x;
    GF_LOG[x] = i;
    x <<= 1;
    if (x & 0x100) x ^= 0x11d;
  }
  for (let i = 255; i < 512; i++) GF_EXP[i] = GF_EXP[i - 255];
}
function gfMul(a, b) {
  return a === 0 || b === 0 ? 0 : GF_EXP[GF_LOG[a] + GF_LOG[b]];
}

function rsDivisor(degree) {
  const result = new Array(degree).fill(0);
  result[degree - 1] = 1;
  let root = 1;
  for (let i = 0; i < degree; i++) {
    for (let j = 0; j < result.length; j++) {
      result[j] = gfMul(result[j], root);
      if (j + 1 < result.length) result[j] ^= result[j + 1];
    }
    root = gfMul(root, 0x02);
  }
  return result;
}

function rsRemainder(data, divisor) {
  const result = new Array(divisor.length).fill(0);
  for (const b of data) {
    const factor = b ^ result.shift();
    result.push(0);
    for (let i = 0; i < divisor.length; i++) {
      result[i] ^= gfMul(divisor[i], factor);
    }
  }
  return result;
}

function dataCapacityCodewords(version) {
  const [ec, blocks, total] = EC_M[version];
  return total - ec * blocks;
}

function encodeDataCodewords(bytes, version) {
  const capacityBits = dataCapacityCodewords(version) * 8;
  const bits = [];
  const push = (value, len) => {
    for (let i = len - 1; i >= 0; i--) bits.push((value >>> i) & 1);
  };
  push(0b0100, 4); // byte mode
  push(bytes.length, 8); // panjang untuk versi 1-9
  for (const b of bytes) push(b, 8);
  // Terminator + pad ke batas byte
  const terminator = Math.min(4, capacityBits - bits.length);
  for (let i = 0; i < terminator; i++) bits.push(0);
  while (bits.length % 8 !== 0) bits.push(0);
  const codewords = [];
  for (let i = 0; i < bits.length; i += 8) {
    let cw = 0;
    for (let j = 0; j < 8; j++) cw = (cw << 1) | bits[i + j];
    codewords.push(cw);
  }
  const pads = [0xec, 0x11];
  for (let i = 0; codewords.length < dataCapacityCodewords(version); i++) {
    codewords.push(pads[i % 2]);
  }
  return codewords;
}

function interleaveWithEc(dataCodewords, version) {
  const [ecPerBlock, numBlocks] = EC_M[version];
  const blockDataLen = Math.floor(dataCodewords.length / numBlocks);
  const divisor = rsDivisor(ecPerBlock);
  const blocks = [];
  for (let i = 0; i < numBlocks; i++) {
    const data = dataCodewords.slice(i * blockDataLen, (i + 1) * blockDataLen);
    blocks.push({ data, ec: rsRemainder(data, divisor) });
  }
  const result = [];
  for (let i = 0; i < blockDataLen; i++) {
    for (const block of blocks) result.push(block.data[i]);
  }
  for (let i = 0; i < ecPerBlock; i++) {
    for (const block of blocks) result.push(block.ec[i]);
  }
  return result;
}

// --- Matriks ---
function makeMatrix(version) {
  const size = version * 4 + 17;
  const modules = Array.from({ length: size }, () => new Array(size).fill(false));
  const isFunction = Array.from({ length: size }, () => new Array(size).fill(false));
  const set = (x, y, dark) => {
    if (x >= 0 && x < size && y >= 0 && y < size) {
      modules[y][x] = dark;
      isFunction[y][x] = true;
    }
  };
  // Timing
  for (let i = 0; i < size; i++) {
    set(6, i, i % 2 === 0);
    set(i, 6, i % 2 === 0);
  }
  // Finder + separator
  const finder = (cx, cy) => {
    for (let dy = -4; dy <= 4; dy++) {
      for (let dx = -4; dx <= 4; dx++) {
        const dist = Math.max(Math.abs(dx), Math.abs(dy));
        set(cx + dx, cy + dy, dist !== 2 && dist !== 4);
      }
    }
  };
  finder(3, 3);
  finder(size - 4, 3);
  finder(3, size - 4);
  // Alignment
  const centers = ALIGNMENT[version];
  for (const cy of centers) {
    for (const cx of centers) {
      // Lewati yang bertumpuk finder
      if ((cx === centers[0] && cy === centers[0]) ||
          (cx === centers[0] && cy === centers[centers.length - 1]) ||
          (cx === centers[centers.length - 1] && cy === centers[0])) continue;
      for (let dy = -2; dy <= 2; dy++) {
        for (let dx = -2; dx <= 2; dx++) {
          set(cx + dx, cy + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1);
        }
      }
    }
  }
  // Cadangan format info (diisi setelah mask dipilih) + dark module
  for (let i = 0; i < 9; i++) {
    set(8, i, true);
    set(i, 8, true);
  }
  for (let i = 0; i < 8; i++) {
    set(size - 1 - i, 8, true);
    set(8, size - 1 - i, true);
  }
  set(8, size - 8, true); // dark module
  return { size, modules, isFunction };
}

function placeData(matrix, codewords, version) {
  const { size, modules, isFunction } = matrix;
  const bits = [];
  for (const cw of codewords) {
    for (let i = 7; i >= 0; i--) bits.push((cw >>> i) & 1);
  }
  for (let i = 0; i < REMAINDER_BITS[version]; i++) bits.push(0);
  let bitIndex = 0;
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5; // lewati kolom timing vertikal
    for (let vert = 0; vert < size; vert++) {
      for (let j = 0; j < 2; j++) {
        const x = right - j;
        const upward = ((right + 1) & 2) === 0;
        const y = upward ? size - 1 - vert : vert;
        if (!isFunction[y][x] && bitIndex < bits.length) {
          modules[y][x] = bits[bitIndex++] === 1;
        }
      }
    }
  }
}

function applyMask(matrix, mask) {
  const { size, modules, isFunction } = matrix;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      if (isFunction[y][x]) continue;
      let invert = false;
      switch (mask) {
        case 0: invert = (x + y) % 2 === 0; break;
        case 1: invert = y % 2 === 0; break;
        case 2: invert = x % 3 === 0; break;
        case 3: invert = (x + y) % 3 === 0; break;
        case 4: invert = (Math.floor(y / 2) + Math.floor(x / 3)) % 2 === 0; break;
        case 5: invert = ((x * y) % 2) + ((x * y) % 3) === 0; break;
        case 6: invert = (((x * y) % 2) + ((x * y) % 3)) % 2 === 0; break;
        case 7: invert = (((x + y) % 2) + ((x * y) % 3)) % 2 === 0; break;
      }
      if (invert) modules[y][x] = !modules[y][x];
    }
  }
}

function drawFormatBits(matrix, mask) {
  const { size, modules } = matrix;
  const data = (0b00 << 3) | mask; // EC level M = 00
  let rem = data;
  for (let i = 0; i < 10; i++) {
    rem = (rem << 1) ^ (((rem >>> 9) & 1) * 0x537);
  }
  const bits = ((data << 10) | (rem & 0x3ff)) ^ 0x5412;
  const getBit = (i) => ((bits >>> i) & 1) === 1;
  // Salinan pertama
  for (let i = 0; i <= 5; i++) modules[i][8] = getBit(i);
  modules[7][8] = getBit(6);
  modules[8][8] = getBit(7);
  modules[8][7] = getBit(8);
  for (let i = 9; i < 15; i++) modules[8][14 - i] = getBit(i);
  // Salinan kedua
  for (let i = 0; i < 8; i++) modules[8][size - 1 - i] = getBit(i);
  for (let i = 8; i < 15; i++) modules[size - 15 + i][8] = getBit(i);
  modules[size - 8][8] = true; // dark module
}

function penaltyScore(matrix) {
  const { size, modules } = matrix;
  let score = 0;
  // Aturan 1: run >=5 sama warna di baris/kolom
  const runPenalty = (line) => {
    let s = 0, runColor = line[0], runLen = 1;
    for (let i = 1; i < line.length; i++) {
      if (line[i] === runColor) runLen++;
      else {
        if (runLen >= 5) s += runLen - 2;
        runColor = line[i]; runLen = 1;
      }
    }
    if (runLen >= 5) s += runLen - 2;
    return s;
  };
  for (let y = 0; y < size; y++) {
    score += runPenalty(modules[y]);
    score += runPenalty(modules.map((row) => row[y]));
  }
  // Aturan 2: blok 2x2 sama warna
  for (let y = 0; y < size - 1; y++) {
    for (let x = 0; x < size - 1; x++) {
      const c = modules[y][x];
      if (c === modules[y][x + 1] && c === modules[y + 1][x] && c === modules[y + 1][x + 1]) {
        score += 3;
      }
    }
  }
  // Aturan 3: pola mirip finder 1:1:3:1:1 dengan ruang 4 modul
  const pattern = [true, false, true, true, true, false, true, false, false, false, false];
  const patternRev = [...pattern].reverse();
  const matchAt = (line, i, pat) => pat.every((v, j) => line[i + j] === v);
  for (let y = 0; y < size; y++) {
    const row = modules[y];
    const col = modules.map((r) => r[y]);
    for (let i = 0; i + 11 <= size; i++) {
      if (matchAt(row, i, pattern) || matchAt(row, i, patternRev)) score += 40;
      if (matchAt(col, i, pattern) || matchAt(col, i, patternRev)) score += 40;
    }
  }
  // Aturan 4: proporsi modul gelap
  let dark = 0;
  for (const row of modules) for (const cell of row) if (cell) dark++;
  const percent = (dark * 100) / (size * size);
  score += Math.floor(Math.abs(percent - 50) / 5) * 10;
  return score;
}

/**
 * Encode teks menjadi matriks QR (array baris boolean, true = gelap).
 * Byte mode UTF-8, EC level M, versi terkecil 1-6 yang muat.
 */
export function encodeQrMatrix(text) {
  const bytes = new TextEncoder().encode(text);
  let version = 0;
  for (let v = 1; v <= 6; v++) {
    // 4 bit mode + 8 bit panjang + data
    if (12 + bytes.length * 8 <= dataCapacityCodewords(v) * 8) { version = v; break; }
  }
  if (!version) throw new Error("teks terlalu panjang untuk QR versi 6-M");
  const codewords = interleaveWithEc(encodeDataCodewords(bytes, version), version);
  let best = null;
  let bestScore = Infinity;
  for (let mask = 0; mask < 8; mask++) {
    const matrix = makeMatrix(version);
    placeData(matrix, codewords, version);
    applyMask(matrix, mask);
    drawFormatBits(matrix, mask);
    const score = penaltyScore(matrix);
    if (score < bestScore) { bestScore = score; best = matrix; }
  }
  return { version, size: best.size, modules: best.modules };
}

/** Gambar QR ke canvas: hitam di atas putih dengan quiet zone 4 modul. */
export function drawQrToCanvas(canvas, text, targetPx = 232) {
  const { size, modules } = encodeQrMatrix(text);
  const quiet = 4;
  const total = size + quiet * 2;
  const scale = Math.max(1, Math.floor(targetPx / total));
  canvas.width = total * scale;
  canvas.height = total * scale;
  const ctx = canvas.getContext("2d");
  ctx.fillStyle = "#ffffff";
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.fillStyle = "#000000";
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      if (modules[y][x]) {
        ctx.fillRect((x + quiet) * scale, (y + quiet) * scale, scale, scale);
      }
    }
  }
  return { size, scale };
}
