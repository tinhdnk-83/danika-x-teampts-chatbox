#!/usr/bin/env node
/**
 * Đóng gói bộ cài macOS (.dmg - Apple UDIF UDZO nén zlib + HFS+ / HFSX chuẩn Apple TN1150)
 * Hỗ trợ đóng gói trực tiếp trên Windows/Linux mà không làm mất:
 *  - POSIX permissions (0755 cho Mach-O binaries, 0644 cho tài nguyên)
 *  - POSIX symbolic links (Frameworks/Versions/Current -> A, Applications -> /Applications)
 *  - Chữ ký Mach-O ad-hoc gốc (CS_LINKER_SIGNED) trên Apple Silicon (arm64) & Intel (x64)
 *  - Mã nguồn đã làm rối RC4 trong app.asar kèm mã băm ElectronAsarIntegrity trong Info.plist
 */
const crypto = require("crypto");
const fs = require("fs");
const os = require("os");
const path = require("path");
const zlib = require("zlib");
const { downloadArtifact } = require("@electron/get");

const HFS_EPOCH_OFFSET = 2082844800; // giây từ 1904-01-01 đến 1970-01-01
const BLOCK_SIZE = 4096;
const SECTOR_SIZE = 512;

// ---------------- CRC32 (chuẩn IEEE 802.3 cho UDIF checksum) ----------------
const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[i] = c >>> 0;
  }
  return t;
})();

function crc32Update(crc, buf) {
  let c = (crc ^ 0xffffffff) >>> 0;
  for (let i = 0; i < buf.length; i++) {
    c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

// ---------------- Đọc ZIP Electron macOS giữ nguyên POSIX mode & symlink ----------------
function parseZip(zipBuf) {
  let eocd = zipBuf.length - 22;
  while (eocd >= 0 && zipBuf.readUInt32LE(eocd) !== 0x06054b50) eocd--;
  if (eocd < 0) throw new Error("Không tìm thấy EOCD trong file ZIP");
  const count = zipBuf.readUInt16LE(eocd + 10);
  let pos = zipBuf.readUInt32LE(eocd + 16);
  const list = [];
  for (let i = 0; i < count; i++) {
    if (zipBuf.readUInt32LE(pos) !== 0x02014b50) throw new Error("Central Directory lỗi");
    const method = zipBuf.readUInt16LE(pos + 10);
    const compSize = zipBuf.readUInt32LE(pos + 20);
    const uncompSize = zipBuf.readUInt32LE(pos + 24);
    const nameLen = zipBuf.readUInt16LE(pos + 28);
    const extraLen = zipBuf.readUInt16LE(pos + 30);
    const commentLen = zipBuf.readUInt16LE(pos + 32);
    const extAttr = zipBuf.readUInt32LE(pos + 38);
    const lfh = zipBuf.readUInt32LE(pos + 42);
    const name = zipBuf.subarray(pos + 46, pos + 46 + nameLen).toString("utf8");
    const mode = (extAttr >>> 16) & 0xffff;
    list.push({
      name,
      mode,
      uncompSize,
      getData() {
        const nLen = zipBuf.readUInt16LE(lfh + 26);
        const xLen = zipBuf.readUInt16LE(lfh + 28);
        const start = lfh + 30 + nLen + xLen;
        const slice = zipBuf.subarray(start, start + compSize);
        if (method === 0) return Buffer.from(slice);
        if (method === 8) return zlib.inflateRawSync(slice);
        throw new Error("Unsupported ZIP compression method: " + method);
      },
    });
    pos += 46 + nameLen + extraLen + commentLen;
  }
  return list;
}

// ---------------- Cây thư mục ảo cho Volume HFS+ ----------------
class VTree {
  constructor(volumeName) {
    this.volumeName = volumeName;
    this.root = { type: "dir", name: volumeName, mode: 0o040755, children: new Map() };
  }

  mkdirp(relPath, mode = 0o040755) {
    const parts = relPath.split("/").filter(Boolean);
    let cur = this.root;
    for (const p of parts) {
      let next = cur.children.get(p);
      if (!next) {
        next = { type: "dir", name: p, mode: mode || 0o040755, children: new Map() };
        cur.children.set(p, next);
      }
      cur = next;
    }
    return cur;
  }

  addFile(relPath, dataOrProvider, mode = 0o100644) {
    const parts = relPath.split("/").filter(Boolean);
    const fileName = parts.pop();
    const dir = this.mkdirp(parts.join("/"));
    const isFn = typeof dataOrProvider === "function";
    const buf = isFn ? null : Buffer.isBuffer(dataOrProvider) ? dataOrProvider : Buffer.from(dataOrProvider);
    dir.children.set(fileName, {
      type: "file",
      name: fileName,
      mode: mode || 0o100644,
      size: isFn ? dataOrProvider.size : buf.length,
      getData: isFn ? dataOrProvider : () => buf,
    });
  }

  addSymlink(relPath, targetStr, mode = 0o120755) {
    const parts = relPath.split("/").filter(Boolean);
    const linkName = parts.pop();
    const dir = this.mkdirp(parts.join("/"));
    const buf = Buffer.from(targetStr, "utf8");
    dir.children.set(linkName, {
      type: "symlink",
      name: linkName,
      mode: (mode & 0o7777) | 0o120000,
      size: buf.length,
      getData: () => buf,
    });
  }

  addHostDir(hostDir, destRelPath) {
    this.mkdirp(destRelPath, 0o040755);
    for (const ent of fs.readdirSync(hostDir, { withFileTypes: true })) {
      const s = path.join(hostDir, ent.name);
      const d = `${destRelPath}/${ent.name}`;
      if (ent.isDirectory()) {
        this.addHostDir(s, d);
      } else {
        const st = fs.statSync(s);
        const fn = () => fs.readFileSync(s);
        fn.size = st.size;
        this.addFile(d, fn, 0o100644);
      }
    }
  }
}

// ---------------- Mã hoá HFS+ Catalog B-Tree (HX / kHFSBinaryCompare) ----------------
function encodeUniStr255(str) {
  const codes = [];
  for (let i = 0; i < str.length; i++) codes.push(str.charCodeAt(i));
  const b = Buffer.alloc(2 + codes.length * 2);
  b.writeUInt16BE(codes.length, 0);
  for (let i = 0; i < codes.length; i++) b.writeUInt16BE(codes[i], 2 + i * 2);
  return { codes, buf: b };
}

function makeCatalogKey(parentID, nameStr) {
  const u = encodeUniStr255(nameStr);
  const keyLen = 4 + u.buf.length; // parentID (4) + UniStr255 (2 + 2*N)
  const buf = Buffer.alloc(2 + keyLen);
  buf.writeUInt16BE(keyLen, 0);
  buf.writeUInt32BE(parentID >>> 0, 2);
  u.buf.copy(buf, 6);
  return { parentID: parentID >>> 0, codes: u.codes, buf };
}

function compareCatalogKeys(a, b) {
  if (a.parentID !== b.parentID) return a.parentID < b.parentID ? -1 : 1;
  const n = Math.min(a.codes.length, b.codes.length);
  for (let i = 0; i < n; i++) {
    if (a.codes[i] !== b.codes[i]) return a.codes[i] < b.codes[i] ? -1 : 1;
  }
  return a.codes.length - b.codes.length;
}

function writeForkData(buf, offset, logicalSize, startBlock, blockCount, clumpSize = 0) {
  buf.writeBigUInt64BE(BigInt(logicalSize), offset);
  buf.writeUInt32BE(clumpSize >>> 0, offset + 8);
  buf.writeUInt32BE(blockCount >>> 0, offset + 12);
  if (blockCount > 0) {
    buf.writeUInt32BE(startBlock >>> 0, offset + 16);
    buf.writeUInt32BE(blockCount >>> 0, offset + 20);
  }
}

function makeFolderRecord(cnid, valence, mode, hfsNow) {
  const b = Buffer.alloc(88);
  b.writeInt16BE(1, 0); // kHFSPlusFolderRecord
  b.writeUInt16BE(0, 2);
  b.writeUInt32BE(valence >>> 0, 4);
  b.writeUInt32BE(cnid >>> 0, 8);
  b.writeUInt32BE(hfsNow, 12);
  b.writeUInt32BE(hfsNow, 16);
  b.writeUInt32BE(hfsNow, 20);
  b.writeUInt32BE(hfsNow, 24);
  b.writeUInt32BE(0, 28);
  // BSDInfo (offset 32..47)
  b.writeUInt32BE(99, 32); // ownerID (_unknown)
  b.writeUInt32BE(99, 36); // groupID (_unknown)
  b.writeUInt8(0, 40);
  b.writeUInt8(0, 41);
  b.writeUInt16BE(mode & 0xffff, 42);
  b.writeUInt32BE(0, 44);
  return b;
}

function makeFileRecord(cnid, mode, isSymlink, size, startBlock, blockCount, hfsNow) {
  const b = Buffer.alloc(248);
  b.writeInt16BE(2, 0); // kHFSPlusFileRecord
  b.writeUInt16BE(0x0002, 2); // kHFSThreadExistsMask
  b.writeUInt32BE(0, 4);
  b.writeUInt32BE(cnid >>> 0, 8);
  b.writeUInt32BE(hfsNow, 12);
  b.writeUInt32BE(hfsNow, 16);
  b.writeUInt32BE(hfsNow, 20);
  b.writeUInt32BE(hfsNow, 24);
  b.writeUInt32BE(0, 28);
  // BSDInfo (32..47)
  b.writeUInt32BE(99, 32);
  b.writeUInt32BE(99, 36);
  b.writeUInt8(0, 40);
  b.writeUInt8(0, 41);
  b.writeUInt16BE(mode & 0xffff, 42);
  b.writeUInt32BE(1, 44); // linkCount = 1
  if (isSymlink) {
    b.write("slnk", 48, "ascii"); // fdType
    b.write("rhap", 52, "ascii"); // fdCreator
  }
  writeForkData(b, 88, size, startBlock, blockCount, 0);
  return b;
}

function makeThreadRecord(isFolder, parentID, nameStr) {
  const u = encodeUniStr255(nameStr);
  const b = Buffer.alloc(8 + u.buf.length);
  b.writeInt16BE(isFolder ? 3 : 4, 0); // 3 = FolderThread, 4 = FileThread
  b.writeUInt16BE(0, 2);
  b.writeUInt32BE(parentID >>> 0, 4);
  u.buf.copy(b, 8);
  return b;
}

function packBTreeNode(nodeSize, kind, height, fLink, bLink, recordBuffers) {
  const node = Buffer.alloc(nodeSize);
  node.writeUInt32BE(fLink >>> 0, 0);
  node.writeUInt32BE(bLink >>> 0, 4);
  node.writeInt8(kind, 8);
  node.writeUInt8(height, 9);
  node.writeUInt16BE(recordBuffers.length, 10);
  node.writeUInt16BE(0, 12);
  let off = 14;
  for (let i = 0; i < recordBuffers.length; i++) {
    node.writeUInt16BE(off, nodeSize - 2 * (i + 1));
    recordBuffers[i].copy(node, off);
    off += recordBuffers[i].length;
  }
  node.writeUInt16BE(off, nodeSize - 2 * (recordBuffers.length + 1));
  return node;
}

function buildCatalogBTree(sortedItems) {
  const NODE_SIZE = 8192;
  const leafRecs = sortedItems.map((it) => ({
    firstKey: it.key,
    buf: Buffer.concat([it.key.buf, it.val]),
  }));

  // Chia records vào các Leaf Nodes (height = 1, kind = -1)
  const leaves = [];
  let cur = [];
  let curBytes = 14 + 2; // descriptor + freeSpace offset
  for (const r of leafRecs) {
    const need = r.buf.length + 2;
    if (cur.length > 0 && curBytes + need > NODE_SIZE - 32) {
      leaves.push(cur);
      cur = [];
      curBytes = 14 + 2;
    }
    cur.push(r);
    curBytes += need;
  }
  if (cur.length > 0) leaves.push(cur);

  // Đánh số node: Node 0 là Header Node; Leaf Nodes bắt đầu từ Node 1
  let nextNodeNum = 1;
  const allNodes = [null]; // giữ chỗ Node 0
  const leafInfos = [];
  for (let i = 0; i < leaves.length; i++) {
    const num = nextNodeNum++;
    leafInfos.push({ nodeNum: num, firstKey: leaves[i][0].firstKey, recs: leaves[i] });
    allNodes.push(null);
  }
  for (let i = 0; i < leafInfos.length; i++) {
    const fLink = i + 1 < leafInfos.length ? leafInfos[i + 1].nodeNum : 0;
    const bLink = i > 0 ? leafInfos[i - 1].nodeNum : 0;
    allNodes[leafInfos[i].nodeNum] = packBTreeNode(
      NODE_SIZE,
      -1,
      1,
      fLink,
      bLink,
      leafInfos[i].recs.map((r) => r.buf)
    );
  }

  // Xây các tầng Index Nodes (kind = 0, height = 2, 3...) nếu có > 1 node ở tầng dưới
  let currentLevel = leafInfos.map((x) => ({ nodeNum: x.nodeNum, firstKey: x.firstKey }));
  let treeDepth = 1;
  while (currentLevel.length > 1) {
    treeDepth++;
    const ptrRecs = currentLevel.map((child) => {
      const b = Buffer.alloc(child.firstKey.buf.length + 4);
      child.firstKey.buf.copy(b, 0);
      b.writeUInt32BE(child.nodeNum >>> 0, child.firstKey.buf.length);
      return { firstKey: child.firstKey, buf: b };
    });
    const groups = [];
    let g = [];
    let gBytes = 14 + 2;
    for (const pr of ptrRecs) {
      const need = pr.buf.length + 2;
      if (g.length > 0 && gBytes + need > NODE_SIZE - 32) {
        groups.push(g);
        g = [];
        gBytes = 14 + 2;
      }
      g.push(pr);
      gBytes += need;
    }
    if (g.length > 0) groups.push(g);

    const idxInfos = [];
    for (let i = 0; i < groups.length; i++) {
      const num = nextNodeNum++;
      idxInfos.push({ nodeNum: num, firstKey: groups[i][0].firstKey, recs: groups[i] });
      allNodes.push(null);
    }
    for (let i = 0; i < idxInfos.length; i++) {
      const fLink = i + 1 < idxInfos.length ? idxInfos[i + 1].nodeNum : 0;
      const bLink = i > 0 ? idxInfos[i - 1].nodeNum : 0;
      allNodes[idxInfos[i].nodeNum] = packBTreeNode(
        NODE_SIZE,
        0,
        treeDepth,
        fLink,
        bLink,
        idxInfos[i].recs.map((r) => r.buf)
      );
    }
    currentLevel = idxInfos.map((x) => ({ nodeNum: x.nodeNum, firstKey: x.firstKey }));
  }

  const rootNode = currentLevel[0].nodeNum;
  const usedNodes = allNodes.length;
  const totalNodes = usedNodes + 4; // chừa 4 free nodes dự phòng
  for (let i = usedNodes; i < totalNodes; i++) allNodes.push(Buffer.alloc(NODE_SIZE));

  // Header Node (Node 0)
  const hdrRec = Buffer.alloc(106);
  hdrRec.writeUInt16BE(treeDepth, 0);
  hdrRec.writeUInt32BE(rootNode, 2);
  hdrRec.writeUInt32BE(sortedItems.length, 6);
  hdrRec.writeUInt32BE(leafInfos[0].nodeNum, 10);
  hdrRec.writeUInt32BE(leafInfos[leafInfos.length - 1].nodeNum, 14);
  hdrRec.writeUInt16BE(NODE_SIZE, 18);
  hdrRec.writeUInt16BE(516, 20); // maxKeyLength
  hdrRec.writeUInt32BE(totalNodes, 22);
  hdrRec.writeUInt32BE(totalNodes - usedNodes, 26);
  hdrRec.writeUInt16BE(0, 30);
  hdrRec.writeUInt32BE(65536, 32); // clumpSize
  hdrRec.writeUInt8(0, 36); // btreeType
  hdrRec.writeUInt8(0xbc, 37); // kHFSBinaryCompare (cho HX)
  hdrRec.writeUInt32BE(0x00000006, 38); // kBTBigKeysMask | kBTVariableIndexKeysMask

  const userRec = Buffer.alloc(128);
  const mapRec = Buffer.alloc(NODE_SIZE - 256); // 7936 bytes = 63488 bits
  if (totalNodes > mapRec.length * 8) throw new Error("Catalog B-Tree vượt quá Map Record đơn");
  for (let i = 0; i < usedNodes; i++) {
    mapRec[i >> 3] |= 1 << (7 - (i & 7));
  }
  allNodes[0] = packBTreeNode(NODE_SIZE, 1, 0, 0, 0, [hdrRec, userRec, mapRec]);
  return Buffer.concat(allNodes);
}

function buildEmptyExtentsBTree() {
  const NODE_SIZE = 4096;
  const hdrRec = Buffer.alloc(106);
  hdrRec.writeUInt16BE(0, 0); // treeDepth = 0
  hdrRec.writeUInt32BE(0, 2); // rootNode = 0
  hdrRec.writeUInt32BE(0, 6); // leafRecords = 0
  hdrRec.writeUInt32BE(0, 10);
  hdrRec.writeUInt32BE(0, 14);
  hdrRec.writeUInt16BE(NODE_SIZE, 18);
  hdrRec.writeUInt16BE(10, 20); // maxKeyLength = 10
  hdrRec.writeUInt32BE(2, 22); // totalNodes = 2
  hdrRec.writeUInt32BE(1, 26); // freeNodes = 1
  hdrRec.writeUInt32BE(65536, 32);
  hdrRec.writeUInt8(0, 36);
  hdrRec.writeUInt8(0, 37);
  hdrRec.writeUInt32BE(0x00000002, 38); // kBTBigKeysMask
  const userRec = Buffer.alloc(128);
  const mapRec = Buffer.alloc(NODE_SIZE - 256);
  mapRec[0] = 0x80; // node 0 used
  const node0 = packBTreeNode(NODE_SIZE, 1, 0, 0, 0, [hdrRec, userRec, mapRec]);
  const node1 = Buffer.alloc(NODE_SIZE);
  return Buffer.concat([node0, node1]);
}

// ---------------- Tạo ảnh đĩa HFS+ + nén thành UDIF UDZO (.dmg) ----------------
function writeDmgFromVTree(vtree, outDmgPath) {
  const hfsNow = Math.floor(Date.now() / 1000) + HFS_EPOCH_OFFSET;

  // 1. Duyệt cây, cấp phát CNID và tính số block cho từng file/symlink
  let nextCnid = 16; // kHFSFirstUserCatalogNodeID
  let folderCount = 0; // không tính root folder (CNID 2)
  let fileCount = 0;
  const filePayloads = []; // { node, blocks, startBlock }
  const catalogEntries = [];

  // Khối 0 dành cho Boot Blocks + Volume Header (offset 1024)
  // Khối 1..N sẽ cấp phát tuần tự cho: ExtentsFile, CatalogFile, AllocationFile, rồi Data Files, và khối cuối cho Alternate Volume Header
  function walkMeasure(dirNode, cnid, parentId) {
    for (const child of dirNode.children.values()) {
      if (child.type === "dir") {
        folderCount++;
        child.cnid = nextCnid++;
        child.parentId = cnid;
        walkMeasure(child, child.cnid, cnid);
      } else {
        fileCount++;
        child.cnid = nextCnid++;
        child.parentId = cnid;
        child.blocks = child.size > 0 ? Math.ceil(child.size / BLOCK_SIZE) : 0;
        if (child.blocks > 0) filePayloads.push(child);
      }
    }
  }
  vtree.root.cnid = 2;
  vtree.root.parentId = 1;
  walkMeasure(vtree.root, 2, 1);

  // Tạm thời tính tổng data blocks để biết kích thước Catalog & Allocation
  const totalDataBlocks = filePayloads.reduce((s, f) => s + f.blocks, 0);
  const extentsBuf = buildEmptyExtentsBTree();
  const extentsBlocks = extentsBuf.length / BLOCK_SIZE; // 2 blocks

  // Để biết chính xác startBlock của từng file trước khi tạo CatalogFile:
  // Ta dựng bản nháp Catalog B-Tree để biết chính xác số block của CatalogFile!
  function collectCatalogItems() {
    const items = [];
    function emitDir(dirNode) {
      items.push({
        key: makeCatalogKey(dirNode.parentId, dirNode.name),
        val: makeFolderRecord(dirNode.cnid, dirNode.children.size, dirNode.mode, hfsNow),
      });
      items.push({
        key: makeCatalogKey(dirNode.cnid, ""),
        val: makeThreadRecord(true, dirNode.parentId, dirNode.name),
      });
      for (const child of dirNode.children.values()) {
        if (child.type === "dir") {
          emitDir(child);
        } else {
          items.push({
            key: makeCatalogKey(child.parentId, child.name),
            val: makeFileRecord(
              child.cnid,
              child.mode,
              child.type === "symlink",
              child.size,
              child.startBlock || 0,
              child.blocks,
              hfsNow
            ),
          });
          items.push({
            key: makeCatalogKey(child.cnid, ""),
            val: makeThreadRecord(false, child.parentId, child.name),
          });
        }
      }
    }
    emitDir(vtree.root);
    items.sort((a, b) => compareCatalogKeys(a.key, b.key));
    return items;
  }

  const dryCatalogBuf = buildCatalogBTree(collectCatalogItems());
  const catalogBlocks = dryCatalogBuf.length / BLOCK_SIZE;

  // Ước lượng tổng số block để tính Allocation bitmap size
  const freeReserveBlocks = 64;
  let estTotalBlocks = 1 + extentsBlocks + catalogBlocks + 16 + totalDataBlocks + freeReserveBlocks + 1;
  const allocBytes = Math.ceil(estTotalBlocks / 8);
  const allocBlocks = Math.ceil(allocBytes / BLOCK_SIZE);

  // Sắp đặt vị trí block chính xác:
  // Block 0: Volume Header
  const extentsStart = 1;
  const catalogStart = extentsStart + extentsBlocks;
  const allocStart = catalogStart + catalogBlocks;
  let curBlock = allocStart + allocBlocks;
  for (const f of filePayloads) {
    f.startBlock = curBlock;
    curBlock += f.blocks;
  }
  const usedDataEndBlock = curBlock; // các block 0 .. usedDataEndBlock - 1 đều đã dùng
  const totalBlocks = usedDataEndBlock + freeReserveBlocks + 1; // block cuối cùng (totalBlocks - 1) chứa Alternate Volume Header
  if (Math.ceil(Math.ceil(totalBlocks / 8) / BLOCK_SIZE) > allocBlocks) {
    throw new Error("Allocation bitmap vượt dự kiến");
  }

  // Dựng Catalog B-Tree thật với startBlock chính xác
  const catalogBuf = buildCatalogBTree(collectCatalogItems());
  if (catalogBuf.length / BLOCK_SIZE !== catalogBlocks) {
    throw new Error("Kích thước Catalog B-Tree thay đổi bất ngờ");
  }

  // Dựng Allocation Bitmap
  const allocBuf = Buffer.alloc(allocBlocks * BLOCK_SIZE);
  for (let b = 0; b < usedDataEndBlock; b++) {
    allocBuf[b >> 3] |= 1 << (7 - (b & 7));
  }
  // Đánh dấu block cuối cùng (Alternate Volume Header) là đã dùng theo chuẩn TN1150
  const lastBlk = totalBlocks - 1;
  allocBuf[lastBlk >> 3] |= 1 << (7 - (lastBlk & 7));

  const freeBlocks = totalBlocks - usedDataEndBlock - 1;

  // Dựng Volume Header (512 bytes)
  const vh = Buffer.alloc(512);
  vh.write("HX", 0, "ascii"); // HFSX signature
  vh.writeUInt16BE(5, 2); // version = 5
  vh.writeUInt32BE(0x80000100 >>> 0, 4); // kHFSVolumeUnmountedBit | kHFSVolumeSoftwareLockBit
  vh.write("HFSX", 8, "ascii");
  vh.writeUInt32BE(0, 12);
  vh.writeUInt32BE(hfsNow, 16); // createDate
  vh.writeUInt32BE(hfsNow, 20); // modifyDate
  vh.writeUInt32BE(0, 24);
  vh.writeUInt32BE(hfsNow, 28); // checkedDate
  vh.writeUInt32BE(fileCount >>> 0, 32);
  vh.writeUInt32BE(folderCount >>> 0, 36);
  vh.writeUInt32BE(BLOCK_SIZE, 40);
  vh.writeUInt32BE(totalBlocks >>> 0, 44);
  vh.writeUInt32BE(freeBlocks >>> 0, 48);
  vh.writeUInt32BE(usedDataEndBlock >>> 0, 52);
  vh.writeUInt32BE(65536, 56);
  vh.writeUInt32BE(65536, 60);
  vh.writeUInt32BE(nextCnid >>> 0, 64);
  vh.writeUInt32BE(1, 68);
  vh.writeBigUInt64BE(1n, 72); // encodingsBitmap
  writeForkData(vh, 112, Math.ceil(totalBlocks / 8), allocStart, allocBlocks, allocBlocks * BLOCK_SIZE);
  writeForkData(vh, 192, extentsBuf.length, extentsStart, extentsBlocks, 65536);
  writeForkData(vh, 272, catalogBuf.length, catalogStart, catalogBlocks, 65536);

  // 2. Nén trực tiếp luồng block HFS+ thành các chunk UDIF UDZO (1MB = 256 blocks = 2048 sectors mỗi chunk)
  const fd = fs.openSync(outDmgPath, "w");
  let compOffset = 0;
  let rawCrc = 0;
  const blkxRuns = [];
  const CHUNK_BLOCKS = 256; // 1 MB

  let chunkBuf = Buffer.alloc(CHUNK_BLOCKS * BLOCK_SIZE);
  let chunkFilledBlocks = 0;
  let chunkStartBlock = 0;

  function flushChunk() {
    if (chunkFilledBlocks === 0) return;
    const rawSlice = chunkBuf.subarray(0, chunkFilledBlocks * BLOCK_SIZE);
    rawCrc = crc32Update(rawCrc, rawSlice);
    const sectorStart = (chunkStartBlock * BLOCK_SIZE) / SECTOR_SIZE;
    const sectorCount = (chunkFilledBlocks * BLOCK_SIZE) / SECTOR_SIZE;

    // Kiểm tra chunk toàn số 0 -> dùng UDZE (0x00000002) tiết kiệm dung lượng
    let allZero = true;
    for (let i = 0; i < rawSlice.length; i++) {
      if (rawSlice[i] !== 0) {
        allZero = false;
        break;
      }
    }
    if (allZero) {
      blkxRuns.push({
        type: 0x00000002,
        sectorStart,
        sectorCount,
        compOffset,
        compLen: 0,
      });
    } else {
      const z = zlib.deflateSync(rawSlice, { level: 6 });
      fs.writeSync(fd, z, 0, z.length, compOffset);
      blkxRuns.push({
        type: 0x80000005, // UDZO zlib
        sectorStart,
        sectorCount,
        compOffset,
        compLen: z.length,
      });
      compOffset += z.length;
    }
    chunkStartBlock += chunkFilledBlocks;
    chunkFilledBlocks = 0;
  }

  function pushBlocks(buf) {
    if (buf.length % BLOCK_SIZE !== 0) throw new Error("pushBlocks phải bội số của BLOCK_SIZE");
    let off = 0;
    let remBlocks = buf.length / BLOCK_SIZE;
    while (remBlocks > 0) {
      const take = Math.min(remBlocks, CHUNK_BLOCKS - chunkFilledBlocks);
      buf.copy(chunkBuf, chunkFilledBlocks * BLOCK_SIZE, off, off + take * BLOCK_SIZE);
      chunkFilledBlocks += take;
      off += take * BLOCK_SIZE;
      remBlocks -= take;
      if (chunkFilledBlocks === CHUNK_BLOCKS) flushChunk();
    }
  }

  // Block 0: 1024 byte 0 + VolumeHeader (512B) + 2560 byte 0
  const blk0 = Buffer.alloc(BLOCK_SIZE);
  vh.copy(blk0, 1024);
  pushBlocks(blk0);
  pushBlocks(extentsBuf);
  pushBlocks(catalogBuf);
  pushBlocks(allocBuf);

  // Các file dữ liệu theo đúng thứ tự startBlock
  for (const f of filePayloads) {
    const data = f.getData();
    if (data.length !== f.size) {
      throw new Error(`Kích thước file không khớp cho ${f.name}: ${data.length} !== ${f.size}`);
    }
    const fullBlocks = Math.floor(data.length / BLOCK_SIZE);
    if (fullBlocks > 0) {
      pushBlocks(data.subarray(0, fullBlocks * BLOCK_SIZE));
    }
    const tail = data.length - fullBlocks * BLOCK_SIZE;
    if (tail > 0) {
      const pad = Buffer.alloc(BLOCK_SIZE);
      data.copy(pad, 0, fullBlocks * BLOCK_SIZE);
      pushBlocks(pad);
    }
  }

  // Các block trống dự phòng
  pushBlocks(Buffer.alloc(freeReserveBlocks * BLOCK_SIZE));

  // Block cuối cùng: Alternate Volume Header nằm ở totalBytes - 1024 (tức offset 3072 trong block 4096 cuối)
  const lastBlockBuf = Buffer.alloc(BLOCK_SIZE);
  vh.copy(lastBlockBuf, BLOCK_SIZE - 1024);
  pushBlocks(lastBlockBuf);
  flushChunk();

  const totalSectors = (totalBlocks * BLOCK_SIZE) / SECTOR_SIZE;
  // Thêm bản ghi kết thúc blkx (0xFFFFFFFF)
  blkxRuns.push({
    type: 0xffffffff,
    sectorStart: totalSectors,
    sectorCount: 0,
    compOffset,
    compLen: 0,
  });

  // 3. Tạo cấu trúc nhị phân `mish` cho blkx
  const mish = Buffer.alloc(204 + blkxRuns.length * 40);
  mish.write("mish", 0, "ascii");
  mish.writeUInt32BE(1, 4); // version = 1
  mish.writeBigUInt64BE(0n, 8); // firstSectorNumber
  mish.writeBigUInt64BE(BigInt(totalSectors), 16); // sectorCount
  mish.writeBigUInt64BE(0n, 24); // dataOffset
  mish.writeUInt32BE(2056, 32); // buffersNeeded
  mish.writeUInt32BE(0, 36); // blockDescriptors
  // Checksum CRC32 tại offset 64
  mish.writeUInt32BE(2, 64); // type = CRC32
  mish.writeUInt32BE(32, 68); // size = 32 bits
  mish.writeUInt32BE(rawCrc >>> 0, 72);
  mish.writeUInt32BE(blkxRuns.length, 200);

  for (let i = 0; i < blkxRuns.length; i++) {
    const r = blkxRuns[i];
    const o = 204 + i * 40;
    mish.writeUInt32BE(r.type >>> 0, o);
    mish.writeUInt32BE(0, o + 4);
    mish.writeBigUInt64BE(BigInt(r.sectorStart), o + 8);
    mish.writeBigUInt64BE(BigInt(r.sectorCount), o + 16);
    mish.writeBigUInt64BE(BigInt(r.compOffset), o + 24);
    mish.writeBigUInt64BE(BigInt(r.compLen), o + 32);
  }

  // Master Checksum chuẩn Apple UDIF: CRC32 trên mảng các giá trị CRC32 (4-byte BE) của các phân vùng blkx
  const rawCrcBE = Buffer.alloc(4);
  rawCrcBE.writeUInt32BE(rawCrc >>> 0, 0);
  const masterCrc = crc32Update(0, rawCrcBE);
  const b64Lines = (mish.toString("base64").match(/.{1,68}/g) || []).map((l) => "\t\t\t\t" + l).join("\n");
  const plistXml = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
\t<key>resource-fork</key>
\t<dict>
\t\t<key>blkx</key>
\t\t<array>
\t\t\t<dict>
\t\t\t\t<key>Attributes</key>
\t\t\t\t<string>0x0050</string>
\t\t\t\t<key>CFName</key>
\t\t\t\t<string>${vtree.volumeName} (Apple_HFSX : 0)</string>
\t\t\t\t<key>Data</key>
\t\t\t\t<data>
${b64Lines}
\t\t\t\t</data>
\t\t\t\t<key>ID</key>
\t\t\t\t<string>-1</string>
\t\t\t\t<key>Name</key>
\t\t\t\t<string>${vtree.volumeName} (Apple_HFSX : 0)</string>
\t\t\t</dict>
\t\t</array>
\t</dict>
</dict>
</plist>
`;
  const xmlBuf = Buffer.from(plistXml, "utf8");
  const xmlOffset = compOffset;
  fs.writeSync(fd, xmlBuf, 0, xmlBuf.length, xmlOffset);

  // 4. Ghi trailer 512-byte `koly` chuẩn UDIF v4
  const koly = Buffer.alloc(512);
  koly.write("koly", 0, "ascii");
  koly.writeUInt32BE(4, 4); // version = 4
  koly.writeUInt32BE(512, 8); // headerSize = 512
  koly.writeUInt32BE(1, 12); // flags = kUDIFFlagsFlattened
  koly.writeBigUInt64BE(0n, 16); // runningDataForkOffset
  koly.writeBigUInt64BE(0n, 24); // dataForkOffset
  koly.writeBigUInt64BE(BigInt(xmlOffset), 32); // dataForkLength
  koly.writeBigUInt64BE(0n, 40); // rsrcForkOffset
  koly.writeBigUInt64BE(0n, 48); // rsrcForkLength
  koly.writeUInt32BE(1, 56); // segmentNumber
  koly.writeUInt32BE(1, 60); // segmentCount
  crypto.randomBytes(16).copy(koly, 64); // segmentID
  // xmlOffset & xmlLength (offset 216..231)
  koly.writeBigUInt64BE(BigInt(xmlOffset), 216);
  koly.writeBigUInt64BE(BigInt(xmlBuf.length), 224);
  // master checksum (offset 352..487)
  koly.writeUInt32BE(2, 352);
  koly.writeUInt32BE(32, 356);
  koly.writeUInt32BE(masterCrc >>> 0, 360);
  koly.writeUInt32BE(2, 488); // imageVariant = 2 (partitionless volume image)
  koly.writeBigUInt64BE(BigInt(totalSectors), 492);

  fs.writeSync(fd, koly, 0, 512, xmlOffset + xmlBuf.length);
  fs.closeSync(fd);
}

// ---------------- Tạo Info.plist hoàn chỉnh cho macOS ----------------
function customizeMacInfoPlist(origXml, { displayName, bundleId, version, iconFile, asarSha256 }) {
  const rep = (xml, key, val) =>
    xml.replace(
      new RegExp(`(<key>${key}</key>\\s*<string>)[^<]*(</string>)`),
      `$1${val}$2`
    );
  let out = origXml;
  out = rep(out, "CFBundleDisplayName", displayName);
  out = rep(out, "CFBundleName", displayName);
  out = rep(out, "CFBundleIdentifier", bundleId);
  out = rep(out, "CFBundleIconFile", iconFile);
  out = rep(out, "CFBundleShortVersionString", version);
  out = rep(out, "CFBundleVersion", version);
  out = rep(out, "LSApplicationCategoryType", "public.app-category.social-networking");
  // Cập nhật ElectronAsarIntegrity từ Resources/default_app.asar sang Resources/app.asar
  out = out.replace(
    /<key>ElectronAsarIntegrity<\/key>\s*<dict>[\s\S]*?<\/dict>\s*<\/dict>/,
    `<key>ElectronAsarIntegrity</key>
\t<dict>
\t\t<key>Resources/app.asar</key>
\t\t<dict>
\t\t\t<key>algorithm</key>
\t\t\t<string>SHA256</string>
\t\t\t<key>hash</key>
\t\t\t<string>${asarSha256}</string>
\t\t</dict>
\t</dict>`
  );
  // Đăng ký URL scheme zalo:// nếu cần và hỗ trợ Dark Mode
  return out;
}

// ---------------- Đóng gói 1 kiến trúc macOS (arm64 hoặc x64) ----------------
async function buildMacDmgForArch({ arch, electronVersion, asarPath, unpackedDir, icnsPath, outDmgPath }) {
  console.log(`\n[macOS DMG] Đang chuẩn bị gói ${arch}...`);
  const zipPath = await downloadArtifact({
    version: electronVersion,
    platform: "darwin",
    arch,
    artifactName: "electron",
  });
  const zipBuf = fs.readFileSync(zipPath);
  const entries = parseZip(zipBuf);

  const asarBuf = fs.readFileSync(asarPath);
  const asarHeaderLen = asarBuf.readUInt32LE(12);
  const asarHeaderSha256 = crypto
    .createHash("sha256")
    .update(asarBuf.subarray(16, 16 + asarHeaderLen))
    .digest("hex");

  const appBundleName = "Danika x TeamPTS - Chatbox.app";
  const vtree = new VTree("Danika x TeamPTS - Chatbox");

  // 1. Đưa toàn bộ Electron.app vào VTree dưới tên "Danika x TeamPTS - Chatbox.app"
  // Giữ nguyên 100% nhị phân Mach-O, POSIX mode (0755/0644) và POSIX symlinks
  for (const ent of entries) {
    if (!ent.name.startsWith("Electron.app/")) continue;
    const sub = ent.name.slice("Electron.app/".length);
    if (!sub) continue;
    // Bỏ default_app.asar và electron.icns gốc
    if (sub === "Contents/Resources/default_app.asar" || sub === "Contents/Resources/electron.icns") {
      continue;
    }
    const targetRel = `${appBundleName}/${sub.replace(/\/$/, "")}`;
    const ftype = ent.mode & 0xf000;
    if (ent.name.endsWith("/") || ftype === 0x4000) {
      vtree.mkdirp(targetRel, ent.mode || 0o040755);
    } else if (ftype === 0xa000) {
      vtree.addSymlink(targetRel, ent.getData().toString("utf8"), ent.mode);
    } else if (sub === "Contents/Info.plist") {
      const origPlist = ent.getData().toString("utf8");
      const newPlist = customizeMacInfoPlist(origPlist, {
        displayName: "Danika x TeamPTS - Chatbox",
        bundleId: "BongBongChat.Zalo",
        version: "1.0.0",
        iconFile: "icon.icns",
        asarSha256: asarHeaderSha256,
      });
      vtree.addFile(targetRel, Buffer.from(newPlist, "utf8"), 0o100644);
    } else {
      const provider = () => ent.getData();
      provider.size = ent.uncompSize;
      vtree.addFile(targetRel, provider, ent.mode || 0o100644);
    }
  }

  // 2. Thêm icon.icns, app.asar (đã làm rối RC4) và app.asar.unpacked (zca-js)
  vtree.addFile(`${appBundleName}/Contents/Resources/icon.icns`, fs.readFileSync(icnsPath), 0o100644);
  const asarProvider = () => fs.readFileSync(asarPath);
  asarProvider.size = asarBuf.length;
  vtree.addFile(`${appBundleName}/Contents/Resources/app.asar`, asarProvider, 0o100644);
  if (unpackedDir && fs.existsSync(unpackedDir)) {
    vtree.addHostDir(unpackedDir, `${appBundleName}/Contents/Resources/app.asar.unpacked`);
  }

  // 3. Tạo symlink kéo-thả chuẩn macOS: Applications -> /Applications
  vtree.addSymlink("Applications", "/Applications", 0o120755);

  // 4. Ghi ra ảnh đĩa nén UDIF HFS+ (.dmg)
  console.log(`[macOS DMG] Đang ghi ảnh đĩa HFS+ UDZO: ${outDmgPath}`);
  writeDmgFromVTree(vtree, outDmgPath);
  const szMb = (fs.statSync(outDmgPath).size / (1024 * 1024)).toFixed(2);
  console.log(`[macOS DMG] Hoàn tất ${path.basename(outDmgPath)} (${szMb} MB)`);
}

module.exports = { buildMacDmgForArch, writeDmgFromVTree, VTree };

if (require.main === module) {
  (async () => {
    const ROOT = path.resolve(__dirname, "..");
    const PKG = JSON.parse(fs.readFileSync(path.join(ROOT, "package.json"), "utf8"));
    const workOut = path.join(
      process.env.LOCALAPPDATA || os.tmpdir(),
      "BongBongChat",
      "release-work",
      "out",
      "win-unpacked",
      "resources"
    );
    const asarPath = path.join(workOut, "app.asar");
    const unpackedDir = path.join(workOut, "app.asar.unpacked");
    const icnsPath = path.join(ROOT, "assets", "icon.icns");
    const distDir = path.join(ROOT, "dist");
    fs.mkdirSync(distDir, { recursive: true });

    if (!fs.existsSync(asarPath)) {
      throw new Error("Chưa tìm thấy app.asar đã làm rối; hãy chạy build-release.js trước.");
    }

    const archs = process.argv.includes("--x64-only")
      ? ["x64"]
      : process.argv.includes("--arm64-only")
      ? ["arm64"]
      : ["arm64", "x64"];

    for (const arch of archs) {
      const outDmg = path.join(
        distDir,
        `Danika-x-TeamPTS-Chatbox-macOS-${PKG.version}-${arch}.dmg`
      );
      await buildMacDmgForArch({
        arch,
        electronVersion: PKG.devDependencies.electron,
        asarPath,
        unpackedDir,
        icnsPath,
        outDmgPath: outDmg,
      });
    }
  })().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
