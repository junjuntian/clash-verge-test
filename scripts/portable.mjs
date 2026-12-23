import fs from "fs-extra";
import path from "path";
import AdmZip from "adm-zip";
import { createRequire } from "module";
import { getOctokit, context } from "@actions/github";

const target = process.argv.slice(2)[0];
const alpha = process.argv.slice(2)[1];

const ARCH_MAP = {
  "x86_64-pc-windows-msvc": "x64",
  "i686-pc-windows-msvc": "x86",
  "aarch64-pc-windows-msvc": "arm64",
};

const PROCESS_MAP = {
  x64: "x64",
  ia32: "x86",
  arm64: "arm64",
};
const arch = target ? ARCH_MAP[target] : PROCESS_MAP[process.arch];

/// 打包绿色版/便携版 (only Windows)
async function resolvePortable() {
  if (process.platform !== "win32") return;

  const releaseDir = target
    ? `./src-tauri/target/${target}/release`
    : `./src-tauri/target/release`;
  const configDir = path.join(releaseDir, ".config");

  if (!(await fs.pathExists(releaseDir))) {
    throw new Error(`could not found the release dir: ${releaseDir}`);
  }

  await fs.ensureDir(configDir);
  await fs.ensureFile(path.join(configDir, "PORTABLE"));

  const zip = new AdmZip();

  const mainExe = (await fs.pathExists(path.join(releaseDir, "Clash Verge.exe")))
    ? path.join(releaseDir, "Clash Verge.exe")
    : path.join(releaseDir, "clash-verge.exe");
  const mihomoExe = (await fs.pathExists(path.join(releaseDir, "verge-mihomo.exe")))
    ? path.join(releaseDir, "verge-mihomo.exe")
    : path.join("./src-tauri/sidecar", `verge-mihomo-${target || "x86_64-pc-windows-msvc"}.exe`);
  const mihomoAlphaExe = (await fs.pathExists(path.join(releaseDir, "verge-mihomo-alpha.exe")))
    ? path.join(releaseDir, "verge-mihomo-alpha.exe")
    : path.join("./src-tauri/sidecar", `verge-mihomo-alpha-${target || "x86_64-pc-windows-msvc"}.exe`);
  const resourcesDir = (await fs.pathExists(path.join(releaseDir, "resources")))
    ? path.join(releaseDir, "resources")
    : "./src-tauri/resources";

  zip.addLocalFile(mainExe, "", "Clash Verge.exe");
  zip.addLocalFile(mihomoExe, "", "verge-mihomo.exe");
  zip.addLocalFile(mihomoAlphaExe, "", "verge-mihomo-alpha.exe");
  zip.addLocalFolder(resourcesDir, "resources");
  zip.addLocalFolder(configDir, ".config");

  const require = createRequire(import.meta.url);
  const packageJson = require("../package.json");
  const { version } = packageJson;

  const zipFile = `Clash.Verge_${version}_${arch}_portable.zip`;
  zip.writeZip(zipFile);

  console.log(`[INFO]: create portable zip successfully: ${zipFile}`);

  // 仅当显式开启上传 Release 时才调用 GitHub API
  if (process.env.UPLOAD_RELEASE !== "true") {
    console.log("[INFO]: skip release upload (UPLOAD_RELEASE !== 'true')");
    return;
  }

  if (process.env.GITHUB_TOKEN === undefined) {
    throw new Error("GITHUB_TOKEN is required when UPLOAD_RELEASE=true");
  }

  const options = { owner: context.repo.owner, repo: context.repo.repo };
  const github = getOctokit(process.env.GITHUB_TOKEN);
  const tag = alpha ? "alpha" : process.env.TAG_NAME || `v${version}`;
  console.log("[INFO]: upload to ", tag);

  const { data: release } = await github.rest.repos.getReleaseByTag({
    ...options,
    tag,
  });

  const assets = release.assets.filter((x) => x.name === zipFile);
  if (assets.length > 0) {
    await github.rest.repos.deleteReleaseAsset({
      ...options,
      asset_id: assets[0].id,
    });
  }

  await github.rest.repos.uploadReleaseAsset({
    ...options,
    release_id: release.id,
    name: zipFile,
    data: zip.toBuffer(),
  });
  console.log(`[INFO]: uploaded ${zipFile} to release ${tag}`);
}

resolvePortable().catch((err) => {
  console.error(err);
  process.exit(1);
});
