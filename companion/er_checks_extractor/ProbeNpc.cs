using System.Globalization;
using System.Text;
using SoulsFormats;
using SoulsFormats.Cryptography;

namespace ErChecksExtractor;

/// <summary>
/// Throwaway verification probe (not shipped logic): resolves each arena's real boss the same way
/// Smithbox does — modded MSB Part.Enemy.NPCParamID -> modded NpcParam.nameId -> NpcName FMG text.
/// Emits a CSV so the result can be cross-checked against the randomizer spoiler log.
/// Usage:
///   er_checks_extractor --probe-npc &lt;regulation.bin&gt; &lt;mapDir&gt; &lt;NpcParam.xml&gt; &lt;menu.msgbnd.dcx&gt; &lt;arena_ref.csv&gt; [out.csv]
/// </summary>
internal static class ProbeNpc
{
    public static int Run(string[] args)
    {
        if (args.Length < 6)
        {
            Console.Error.WriteLine(
                "Usage: er_checks_extractor --probe-npc <regulation.bin> <mapDir> <NpcParam.xml> <menu.msgbnd.dcx> <arena_ref.csv> [out.csv]");
            return 1;
        }

        var regPath = args[1];
        var mapDir = args[2];
        var defPath = args[3];
        var msgbndPath = args[4];
        var csvPath = args[5];
        var outPath = args.Length > 6 ? args[6] : "npc_probe.csv";

        // Oodle is needed to decompress the encrypted regulation.bin.
        EnsureOodle(Path.GetDirectoryName(Path.GetFullPath(regPath)) ?? ".");

        var idToNameId = LoadNpcParamNameIds(regPath, defPath);
        Console.WriteLine($"NpcParam rows: {idToNameId.Count}");

        // Multiple msgbnd paths merged left-to-right (later paths override): pass the base game
        // item.msgbnd plus the mod's item_dlc02.msgbnd so `editnames` overrides win.
        var nameIdToText = new Dictionary<int, string>();
        foreach (var p in msgbndPath.Split(';', StringSplitOptions.RemoveEmptyEntries))
        {
            var part = LoadNpcNameFmg(p.Trim());
            foreach (var kv in part)
                nameIdToText[kv.Key] = kv.Value;
            Console.WriteLine($"  merged {part.Count} NpcName entries from {Path.GetFileName(p.Trim())}");
        }
        Console.WriteLine($"NpcName FMG entries (merged): {nameIdToText.Count}");

        var entityToNpc = IndexNpcByEntity(mapDir);
        Console.WriteLine($"MSB enemy entities: {entityToNpc.Count}");

        var sb = new StringBuilder();
        sb.AppendLine("flag_id;msb_entity_id;vanilla_model;vanilla_boss;placed_model;npc_param_id;chara_init_id;name_id;bhv_id;resolved_name");

        var resolved = 0;
        var missingEntity = 0;
        foreach (var (flagId, entityId, model, boss) in ReadArenaRef(csvPath))
        {
            if (!entityToNpc.TryGetValue(entityId, out var placed))
            {
                missingEntity++;
                sb.AppendLine($"{flagId};{entityId};{model};{boss};;;;;;<entity not in MSB>");
                continue;
            }

            var (nameId, bhv) = idToNameId.TryGetValue(placed.NpcParamId, out var np) ? np : (-1, -1);
            string name = nameId >= 0 && nameIdToText.TryGetValue(nameId, out var t) ? t : "";
            if (!string.IsNullOrWhiteSpace(name))
                resolved++;

            sb.AppendLine(
                $"{flagId};{entityId};{model};{boss};{placed.Model};{placed.NpcParamId};{placed.CharaInitId};{nameId};{bhv};{name}");
        }

        File.WriteAllText(outPath, sb.ToString());
        Console.WriteLine(
            $"Wrote {Path.GetFullPath(outPath)}: {resolved} names resolved, {missingEntity} arenas absent from MSB.");
        return 0;
    }

    private static Dictionary<long, (int NameId, int Bhv)> LoadNpcParamNameIds(string regPath, string defPath)
    {
        var bnd = RegulationDecryptor.DecryptERRegulation(regPath);
        PARAM? npc = null;
        foreach (var file in bnd.Files)
        {
            if (file.Name.EndsWith("NpcParam.param", StringComparison.OrdinalIgnoreCase))
            {
                npc = PARAM.Read(file.Bytes);
                break;
            }
        }
        if (npc is null)
            throw new InvalidOperationException("NpcParam.param not found in regulation");

        var def = PARAMDEF.XmlDeserialize(defPath, true);
        npc.ApplyParamdef(def);

        var result = new Dictionary<long, (int NameId, int Bhv)>();
        foreach (var row in npc.Rows)
            result[row.ID] = (Convert.ToInt32(row["nameId"].Value), Convert.ToInt32(row["behaviorVariationId"].Value));
        return result;
    }

    private static Dictionary<int, string> LoadNpcNameFmg(string msgbndPath)
    {
        var bytes = File.ReadAllBytes(msgbndPath);
        if (DCX.Is(bytes))
            bytes = DCX.Decompress(bytes).ToArray();

        var bnd = BND4.Read(bytes);
        var result = new Dictionary<int, string>();
        foreach (var file in bnd.Files)
        {
            // Character names live in the "NpcName" FMG (Smithbox category "Title_Characters").
            if (!file.Name.Contains("NpcName", StringComparison.OrdinalIgnoreCase))
                continue;
            var fmg = FMG.Read(file.Bytes);
            foreach (var entry in fmg.Entries)
            {
                if (!string.IsNullOrWhiteSpace(entry.Text))
                    result[entry.ID] = entry.Text.Replace("\n", " ").Trim();
            }
        }
        return result;
    }

    private readonly record struct PlacedEnemy(string Model, int NpcParamId, int CharaInitId);

    private static Dictionary<uint, PlacedEnemy> IndexNpcByEntity(string mapDir)
    {
        var index = new Dictionary<uint, PlacedEnemy>();
        foreach (var file in Directory.EnumerateFiles(mapDir, "m*.msb.dcx", SearchOption.AllDirectories))
        {
            MSBE msb;
            try { msb = MSBE.Read(file); }
            catch (Exception e)
            {
                Console.Error.WriteLine($"warn: failed to read {Path.GetFileName(file)}: {e.Message}");
                continue;
            }

            foreach (var part in msb.Parts.GetEntries())
            {
                int npcParamId;
                int charaInitId;
                switch (part)
                {
                    case MSBE.Part.Enemy en:
                        npcParamId = en.NPCParamID;
                        charaInitId = en.CharaInitID;
                        break;
                    case MSBE.Part.DummyEnemy de:
                        npcParamId = de.NPCParamID;
                        charaInitId = de.CharaInitID;
                        break;
                    default:
                        continue;
                }
                if (part.EntityID == 0)
                    continue;
                var model = NormalizeModel(part.ModelName ?? part.Name) ?? "";
                index.TryAdd((uint)part.EntityID, new PlacedEnemy(model, npcParamId, charaInitId));
            }
        }
        return index;
    }

    private static string? NormalizeModel(string? raw)
    {
        if (string.IsNullOrEmpty(raw))
            return null;
        var m = System.Text.RegularExpressions.Regex.Match(raw, @"c\d{4}", System.Text.RegularExpressions.RegexOptions.IgnoreCase);
        return m.Success ? m.Value.ToLowerInvariant() : null;
    }

    private static IEnumerable<(uint FlagId, uint EntityId, string Model, string Boss)> ReadArenaRef(string csvPath)
    {
        var first = true;
        foreach (var raw in File.ReadLines(csvPath))
        {
            var line = raw.Trim();
            if (line.Length == 0)
                continue;
            if (first)
            {
                first = false;
                if (line.StartsWith("flag_id", StringComparison.OrdinalIgnoreCase))
                    continue;
            }
            var cols = line.Split(';');
            if (cols.Length < 4)
                continue;
            if (!uint.TryParse(cols[0].Trim(), out var flag))
                continue;
            if (!uint.TryParse(cols[1].Trim(), out var entity))
                continue;
            yield return (flag, entity, cols[2].Trim(), cols[3].Trim());
        }
    }

    private static void EnsureOodle(string regulationDir)
    {
        var exeDir = AppContext.BaseDirectory;
        if (Directory.GetFiles(exeDir, "oo2core_*.dll").Length > 0)
        {
            Directory.SetCurrentDirectory(exeDir);
            return;
        }
        var dir = new DirectoryInfo(regulationDir);
        while (dir is not null)
        {
            var src = Directory.GetFiles(dir.FullName, "oo2core_*.dll").FirstOrDefault();
            if (src is not null)
            {
                File.Copy(src, Path.Combine(exeDir, Path.GetFileName(src)), overwrite: true);
                break;
            }
            dir = dir.Parent;
        }
        Directory.SetCurrentDirectory(exeDir);
    }
}
