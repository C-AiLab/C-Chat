// C-Chat Plugin System Architecture Design v0.1 — docx generator
// R2 cover (CM-2 palette) + TOC section (Roman) + body (Arabic)
const {
  Document, Packer, Paragraph, TextRun, Table, TableRow, TableCell,
  PageBreak, Header, Footer, PageNumber, NumberFormat, SectionType,
  AlignmentType, HeadingLevel, WidthType, BorderStyle, ShadingType,
  TableOfContents, TableLayoutType, PageOrientation,
} = require("docx");
const fs = require("fs");

// ───────────────────────── palette (CM-2 Blue Orange) ─────────────────────────
const P = {
  bg: "FEFEFE", primary: "1284BA", accent: "FF862F",
  cover: { titleColor: "1284BA", subtitleColor: "606060", metaColor: "707070", footerColor: "A0A0A0" },
  table: { headerBg: "1284BA", headerText: "FFFFFF", accentLine: "1284BA", innerLine: "D8E4EC", surface: "EDF4F9" },
  body: "000000", secondary: "606060",
};
const CODE_BG = "F2F5F8";

// ───────────────────────── cover helpers (from design-system) ─────────────────
function splitTitleLines(title, charsPerLine) {
  if (title.length <= charsPerLine) return [title];
  const breakAfter = new Set([...'\uff0c\u3002\u3001\uff1b\uff1a\uff01\uff1f', ...'\u7684\u4e0e\u548c\u53ca\u4e4b\u5728\u4e8e\u4e3a', ...'-_\u2014\u2013\u00b7/', ...' \t']);
  const lines = [];
  let remaining = title;
  while (remaining.length > charsPerLine) {
    let breakAt = -1;
    for (let i = charsPerLine; i >= Math.floor(charsPerLine * 0.6); i--) {
      if (i < remaining.length && breakAfter.has(remaining[i - 1])) { breakAt = i; break; }
    }
    if (breakAt === -1) {
      const limit = Math.min(remaining.length, Math.ceil(charsPerLine * 1.3));
      for (let i = charsPerLine + 1; i < limit; i++) {
        if (breakAfter.has(remaining[i - 1])) { breakAt = i; break; }
      }
    }
    if (breakAt === -1) {
      breakAt = charsPerLine;
      const prevChar = remaining[breakAt - 1], nextChar = remaining[breakAt];
      if (prevChar && nextChar && !breakAfter.has(prevChar) && !breakAfter.has(nextChar) &&
          /[\u4e00-\u9fff]/.test(prevChar) && /[\u4e00-\u9fff]/.test(nextChar)) breakAt = breakAt - 1;
    }
    lines.push(remaining.slice(0, breakAt).trim());
    remaining = remaining.slice(breakAt).trim();
  }
  if (remaining) lines.push(remaining);
  if (lines.length > 1 && lines[lines.length - 1].length <= 2) {
    const last = lines.pop();
    lines[lines.length - 1] += last;
  }
  return lines;
}
function calcTitleLayout(title, maxWidthTwips, preferredPt = 40, minPt = 24) {
  const charWidth = (pt) => pt * 20;
  const charsPerLine = (pt) => Math.floor(maxWidthTwips / charWidth(pt));
  let titlePt = preferredPt, lines;
  while (titlePt >= minPt) {
    const cpl = charsPerLine(titlePt);
    if (cpl < 2) { titlePt -= 2; continue; }
    lines = splitTitleLines(title, cpl);
    if (lines.length <= 3) break;
    titlePt -= 2;
  }
  if (!lines || lines.length > 3) {
    lines = splitTitleLines(title, charsPerLine(minPt));
    titlePt = minPt;
  }
  return { titlePt, titleLines: lines };
}
const NB = { style: BorderStyle.NONE, size: 0, color: "FFFFFF" };
const noBorders = { top: NB, bottom: NB, left: NB, right: NB };
const allNoBorders = { top: NB, bottom: NB, left: NB, right: NB, insideHorizontal: NB, insideVertical: NB };

function buildCoverR2(config) {
  const PAL = config.palette;
  const padL = 1400, padR = 1400;
  const { titlePt, titleLines } = calcTitleLayout(config.title, 11906 - padL - padR, 40, 24);
  const titleSize = titlePt * 2;
  const thickBorder = { style: BorderStyle.SINGLE, size: 18, color: PAL.accent, space: 20 };
  const children = [];
  children.push(new Paragraph({
    indent: { left: padL - 400, right: padR - 400 }, spacing: { before: 1200, after: 200 },
    border: { top: thickBorder }, children: [],
  }));
  children.push(new Paragraph({ spacing: { before: 1800 } }));
  if (config.englishLabel) {
    children.push(new Paragraph({
      alignment: AlignmentType.CENTER, spacing: { after: 500 },
      children: [new TextRun({ text: config.englishLabel.split("").join("  "),
        size: 18, color: PAL.accent, font: { ascii: "Calibri" }, characterSpacing: 40 })],
    }));
  }
  for (let i = 0; i < titleLines.length; i++) {
    children.push(new Paragraph({
      alignment: AlignmentType.CENTER,
      spacing: { after: i < titleLines.length - 1 ? 80 : 300, line: Math.ceil(titlePt * 23), lineRule: "atLeast" },
      children: [new TextRun({ text: titleLines[i], size: titleSize, bold: true,
        color: PAL.cover.titleColor, font: { eastAsia: "SimHei", ascii: "Arial" } })],
    }));
  }
  if (config.subtitle) {
    children.push(new Paragraph({
      alignment: AlignmentType.CENTER, spacing: { after: 400 },
      children: [new TextRun({ text: config.subtitle, size: 24, color: PAL.cover.subtitleColor,
        font: { eastAsia: "Microsoft YaHei", ascii: "Arial" } })],
    }));
  }
  children.push(new Paragraph({ spacing: { before: 1200 } }));
  for (const line of (config.metaLines || [])) {
    children.push(new Paragraph({
      alignment: AlignmentType.CENTER,
      spacing: { after: 100, line: Math.ceil(18 * 23), lineRule: "atLeast" },
      children: [new TextRun({ text: line, size: 36, color: PAL.cover.metaColor,
        font: { eastAsia: "Microsoft YaHei", ascii: "Arial" } })],
    }));
  }
  children.push(new Paragraph({ spacing: { before: 2000 } }));
  children.push(new Paragraph({
    alignment: AlignmentType.CENTER,
    indent: { left: padL - 400, right: padR - 400 }, spacing: { before: 200 },
    border: { bottom: thickBorder },
    children: [new TextRun({ text: config.footerRight || "", size: 18, color: PAL.cover.footerColor, font: { ascii: "Arial" } })],
  }));
  return [new Table({
    width: { size: 100, type: WidthType.PERCENTAGE },
    layout: TableLayoutType.FIXED,
    borders: allNoBorders,
    rows: [new TableRow({
      height: { value: 16838, rule: "exact" },
      children: [new TableCell({
        shading: { type: ShadingType.CLEAR, fill: PAL.bg }, borders: noBorders,
        children,
      })],
    })],
  })];
}

// ───────────────────────── body helpers ─────────────────────────
function h1(text) {
  return new Paragraph({
    heading: HeadingLevel.HEADING_1,
    spacing: { before: 400, after: 180, line: 312 },
    children: [new TextRun({ text, bold: true, size: 32, color: P.primary, font: { eastAsia: "SimHei", ascii: "Arial" } })],
  });
}
function h2(text) {
  return new Paragraph({
    heading: HeadingLevel.HEADING_2,
    spacing: { before: 280, after: 130, line: 312 },
    children: [new TextRun({ text, bold: true, size: 28, color: P.primary, font: { eastAsia: "SimHei", ascii: "Arial" } })],
  });
}
function h3(text) {
  return new Paragraph({
    heading: HeadingLevel.HEADING_3,
    spacing: { before: 220, after: 100, line: 312 },
    children: [new TextRun({ text, bold: true, size: 24, color: P.primary, font: { eastAsia: "SimHei", ascii: "Arial" } })],
  });
}
// body paragraph; accepts string or array of TextRuns
function body(content, opts = {}) {
  const runs = typeof content === "string"
    ? [new TextRun({ text: content, size: 24, color: P.body, font: { eastAsia: "SimSun", ascii: "Times New Roman" } })]
    : content;
  return new Paragraph({
    alignment: AlignmentType.JUSTIFIED,
    indent: { firstLine: opts.noIndent ? 0 : 480 },
    spacing: { line: 312, after: opts.after != null ? opts.after : 80 },
    keepNext: opts.keepNext || false,
    children: runs,
  });
}
function r(text, o = {}) { // TextRun shorthand
  return new TextRun({
    text, size: o.size || 24, bold: o.bold || false, italics: o.italics || false,
    color: o.color || P.body,
    font: o.font || { eastAsia: "SimSun", ascii: "Times New Roman" },
  });
}
function codeInline(text) {
  return new TextRun({ text, size: 22, color: "0F4C75", font: { ascii: "Consolas", eastAsia: "Microsoft YaHei" } });
}
// code block: array of lines → shaded monospace paragraphs
function codeBlock(lines, opts = {}) {
  const maxW = Math.max(...lines.map(l => l.length));
  return lines.map((line, i) => new Paragraph({
    alignment: AlignmentType.LEFT,
    spacing: { line: 264, lineRule: "atLeast", before: i === 0 ? 120 : 0, after: i === lines.length - 1 ? 160 : 0 },
    shading: { type: ShadingType.CLEAR, fill: CODE_BG },
    indent: { left: 200, right: 200 },
    border: { left: { style: BorderStyle.SINGLE, size: 16, color: P.primary, space: 8 } },
    keepNext: i < lines.length - 1,
    children: [new TextRun({
      text: line.length ? line : " ",
      size: opts.size || 17,
      color: "1A2530",
      font: { ascii: "Consolas", eastAsia: "Microsoft YaHei" },
    })],
  }));
}
function caption(text, type = "fig") {
  return new Paragraph({
    alignment: AlignmentType.CENTER,
    spacing: { before: type === "fig" ? 80 : 200, after: type === "fig" ? 220 : 100, line: 280 },
    keepNext: type === "tab",
    children: [new TextRun({ text, size: 21, bold: type === "tab", color: P.secondary, font: { eastAsia: "Microsoft YaHei", ascii: "Calibri" } })],
  });
}
function cell(text, o = {}) {
  const lines = Array.isArray(text) ? text : [text];
  return new TableCell({
    width: o.w ? { size: o.w, type: WidthType.PERCENTAGE } : undefined,
    shading: o.fill ? { type: ShadingType.CLEAR, fill: o.fill } : undefined,
    margins: { top: 70, bottom: 70, left: 110, right: 110 },
    verticalAlign: "top",
    children: lines.map(t => new Paragraph({
      alignment: o.center ? AlignmentType.CENTER : AlignmentType.LEFT,
      spacing: { line: 276 },
      children: [new TextRun({
        text: String(t), size: o.size || 21, bold: o.bold || false,
        color: o.color || P.body,
        font: o.mono ? { ascii: "Consolas", eastAsia: "Microsoft YaHei" } : { eastAsia: "Microsoft YaHei", ascii: "Calibri" },
      })],
    })),
  });
}
function tbl(headers, rows, widths, opts = {}) {
  return new Table({
    width: { size: 100, type: WidthType.PERCENTAGE },
    layout: TableLayoutType.FIXED,
    borders: {
      top: { style: BorderStyle.SINGLE, size: 8, color: P.table.accentLine },
      bottom: { style: BorderStyle.SINGLE, size: 8, color: P.table.accentLine },
      left: NB, right: NB,
      insideHorizontal: { style: BorderStyle.SINGLE, size: 2, color: P.table.innerLine },
      insideVertical: NB,
    },
    rows: [
      new TableRow({
        tableHeader: true, cantSplit: true,
        children: headers.map((t, i) => cell(t, { w: widths[i], fill: P.table.headerBg, color: P.table.headerText, bold: true, center: true })),
      }),
      ...rows.map((row, ri) => new TableRow({
        cantSplit: true,
        children: row.map((c, i) => (c instanceof TableCell) ? c : cell(c, {
          w: widths[i],
          fill: opts.zebra && ri % 2 === 1 ? P.table.surface : undefined,
          mono: opts.monoCols ? opts.monoCols.includes(i) : false,
        })),
      })),
    ],
  });
}
function bullet(text, opts = {}) {
  return new Paragraph({
    bullet: { level: 0 },
    alignment: AlignmentType.LEFT,
    spacing: { line: 312, after: 60 },
    children: typeof text === "string"
      ? [new TextRun({ text, size: 24, color: P.body, font: { eastAsia: "SimSun", ascii: "Times New Roman" } })]
      : text,
  });
}

module.exports = {
  Document, Packer, Paragraph, TextRun, Table, TableRow, TableCell, PageBreak, Header, Footer,
  PageNumber, NumberFormat, SectionType, AlignmentType, HeadingLevel, WidthType, BorderStyle,
  ShadingType, TableOfContents, TableLayoutType, fs,
  P, CODE_BG, buildCoverR2, h1, h2, h3, body, r, codeInline, codeBlock, caption, cell, tbl, bullet, noBorders,
};
