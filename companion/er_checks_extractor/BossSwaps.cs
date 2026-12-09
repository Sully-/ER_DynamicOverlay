using System.Globalization;
using System.Text;
using System.Text.RegularExpressions;
using SoulsFormats;

namespace ErChecksExtractor;

/// <summary>
/// Resolves the enemy-randomizer boss swaps for a modded seed by reading the mod's MSB map files
/// and matching each arena's placed enemy against the (embedded) vanilla reference table.
///
/// Identity is resolved statically, without the spoiler log:
/// - Most bosses have a unique chr model, so <c>model -&gt; source arena flag</c> names them.
/// - Humanoid bosses all share model <c>c0000</c> (Patches/Vyke/Gideon/Esgar/...). They are
///   disambiguated by <see cref="MSBE.Part.Enemy.CharaInitID"/> (the CharaInitParam row that
///   determines a human's inventory/appearance), which the randomizer preserves so the right
///   character is rendered. That yields a reliable <c>CharaInitID -&gt; source arena flag</c> map.
///
/// Emits <c>boss_swaps.toml</c>: per arena flag, the source boss (its canonical arena flag) plus a
/// <c>swapped</c> marker. Unresolved placements fall back to the raw model.
/// </summary>
internal static partial class BossSwaps
{
    [GeneratedRegex(@"c\d{4}", RegexOptions.IgnoreCase)]
    private static partial Regex ChrModelRegex();

    private readonly record struct ArenaRef(
        uint FlagId,
        uint MsbEntityId,
        string Model,
        int CharaInitId,
        int NpcParamId,
        string Boss);

    private readonly record struct Placed(string Model, int CharaInitId, int NpcParamId);

    /// <summary>
    /// Reads the mod's map MSBs (sibling of regulation.bin) and writes boss_swaps.toml. When the
    /// mod ships no map/mapstudio folder (no enemy randomizer), deletes any boss_swaps.toml left by
    /// a previous seed so the overlay falls back to vanilla arenas.
    /// </summary>
    public static void TryWrite(string regulationPath, string outPath, string regulationHash)
    {
        var modRoot = Path.GetDirectoryName(Path.GetFullPath(regulationPath));
        if (modRoot is null)
        {
            Console.Error.WriteLine("warn: cannot resolve mod root for boss swaps");
            return;
        }

        var mapDir = Path.Combine(modRoot, "map", "mapstudio");
        if (!Directory.Exists(mapDir))
        {
            Console.Error.WriteLine(
                $"info: no map/mapstudio under {modRoot}; skipping boss swaps (no enemy rando)");
            if (File.Exists(outPath))
            {
                File.Delete(outPath);
            }
            return;
        }

        var arenaRefs = LoadArenaRef();
        if (arenaRefs.Count == 0)
        {
            Console.Error.WriteLine("warn: embedded boss_arena_ref.csv is empty; skipping boss swaps");
            return;
        }

        // Reverse indexes for identity resolution (first occurrence wins).
        var flagByNpcParam = new Dictionary<int, uint>();
        var flagByCharaInit = new Dictionary<int, uint>();
        var flagByModel = new Dictionary<string, uint>(StringComparer.OrdinalIgnoreCase);
        var bossByFlag = new Dictionary<uint, string>();
        foreach (var a in arenaRefs)
        {
            if (a.NpcParamId > 0)
                flagByNpcParam.TryAdd(a.NpcParamId, a.FlagId);
            if (a.CharaInitId > 0)
                flagByCharaInit.TryAdd(a.CharaInitId, a.FlagId);
            if (a.Model.Length != 0)
                flagByModel.TryAdd(a.Model, a.FlagId);
            bossByFlag.TryAdd(a.FlagId, a.Boss);
        }

        // Source-only aliases: multi-phase / component bosses (e.g. Beast Clergyman, Rennala phase
        // 1) that the randomizer can place as a distinct enemy. Keyed by their own NPCParamID onto a
        // synthetic id the overlay localizes via the [[alias]] table. These take priority so a
        // placed phase resolves to its own name instead of the combined arena boss.
        foreach (var (npcParamId, aliasId) in LoadSourceAliases())
            flagByNpcParam[npcParamId] = aliasId;

        // A few bosses have a distinct "combat" model that differs from the model used in their own
        // tracked arena, so the randomizer places a model our reference never lists. Alias the
        // combat model onto the arena model so these resolve to the right boss flag.
        //   c2030 = Rennala      (her own arena 14000800 uses the illusory puppet c2031)
        //   c2190 = Radagon      (his arena 19000800 is the shared "Radagon & Elden Beast" c2200)
        foreach (var (combatModel, arenaModel) in new[] { ("c2030", "c2031"), ("c2190", "c2200") })
        {
            if (flagByModel.TryGetValue(arenaModel, out var f))
                flagByModel.TryAdd(combatModel, f);
        }

        var placedByEntity = IndexPlacedByEntity(mapDir);
        if (placedByEntity.Count == 0)
        {
            Console.Error.WriteLine($"warn: no enemy parts found under {mapDir}; skipping boss swaps");
            return;
        }

        var sb = new StringBuilder();
        sb.AppendLine("# Generated by er_checks_extractor. Do not edit by hand.");
        sb.AppendLine($"regulation_sha256 = \"{regulationHash}\"");
        sb.AppendLine();
        sb.AppendLine("[swaps]");

        var resolved = 0;
        var swapped = 0;
        var unresolved = 0;
        // Emit deterministically by arena flag.
        foreach (var arena in arenaRefs.OrderBy(a => a.FlagId))
        {
            if (!placedByEntity.TryGetValue(arena.MsbEntityId, out var placed))
                continue;
            resolved++;

            // Resolve the source boss's canonical arena flag, most precise key first:
            //   1. NPCParamID  — uniquely identifies a boss; kept from vanilla for most enemies and
            //      disambiguates creatures that share a model (e.g. Smarag vs Adula, both c4502).
            //   2. CharaInitID — for humanoids (c0000) the randomizer rewrites NPCParamID into a
            //      custom scaled row, so fall back to the preserved appearance id.
            //   3. chr model   — coarse fallback (+ known combat-model aliases).
            uint sourceFlag = 0;
            if (placed.NpcParamId > 0 && flagByNpcParam.TryGetValue(placed.NpcParamId, out var f0))
                sourceFlag = f0;
            else if (placed.CharaInitId > 0 && flagByCharaInit.TryGetValue(placed.CharaInitId, out var f1))
                sourceFlag = f1;
            else if (flagByModel.TryGetValue(placed.Model, out var f2))
                sourceFlag = f2;

            // Swapped = the occupant is a different boss than the arena's vanilla one. Compare by
            // boss name so homonyms (e.g. the three Ghostflame Dragons) don't count as swaps, while
            // same-model different bosses (Smarag vs Adula) do.
            bool isSwapped;
            if (sourceFlag != 0 && bossByFlag.TryGetValue(sourceFlag, out var sourceName))
                isSwapped = !string.Equals(sourceName, arena.Boss, StringComparison.OrdinalIgnoreCase);
            else
                isSwapped =
                    !string.Equals(placed.Model, arena.Model, StringComparison.OrdinalIgnoreCase)
                    || placed.CharaInitId != arena.CharaInitId;
            if (isSwapped)
                swapped++;

            var swappedToml = isSwapped ? "true" : "false";
            if (sourceFlag != 0)
            {
                sb.AppendLine($"{arena.FlagId} = {{ boss = {sourceFlag}, swapped = {swappedToml} }}");
            }
            else
            {
                unresolved++;
                sb.AppendLine(
                    $"{arena.FlagId} = {{ model = \"{placed.Model}\", swapped = {swappedToml} }}");
            }
        }

        var full = Path.GetFullPath(outPath);
        File.WriteAllText(full, sb.ToString());
        Console.WriteLine(
            $"Wrote {full}: {resolved} arenas resolved, {swapped} swapped, "
                + $"{unresolved} unresolved (of {arenaRefs.Count} arenas).");
    }

    private static List<ArenaRef> LoadArenaRef()
    {
        var result = new List<ArenaRef>();
        var asm = System.Reflection.Assembly.GetExecutingAssembly();
        using var stream = asm.GetManifestResourceStream("boss_arena_ref.csv");
        if (stream is null)
        {
            Console.Error.WriteLine("warn: embedded boss_arena_ref.csv resource is missing");
            return result;
        }

        using var reader = new StreamReader(stream, Encoding.UTF8);
        var first = true;
        string? line;
        while ((line = reader.ReadLine()) is not null)
        {
            line = line.Trim();
            if (line.Length == 0)
                continue;
            if (first)
            {
                first = false;
                if (line.StartsWith("flag_id", StringComparison.OrdinalIgnoreCase))
                    continue;
            }

            // flag_id;msb_entity_id;model;chara_init_id;npc_param_id;boss
            var cols = line.Split(';');
            if (cols.Length < 6)
                continue;
            if (!uint.TryParse(cols[0].Trim(), out var flagId))
                continue;
            if (!uint.TryParse(cols[1].Trim(), out var entityId))
                continue;
            var model = cols[2].Trim();
            if (!int.TryParse(cols[3].Trim(), NumberStyles.Integer, CultureInfo.InvariantCulture, out var charaInit))
                charaInit = -1;
            if (!int.TryParse(cols[4].Trim(), NumberStyles.Integer, CultureInfo.InvariantCulture, out var npcParam))
                npcParam = -1;
            var boss = string.Join(';', cols[5..]).Trim();
            result.Add(new ArenaRef(flagId, entityId, model, charaInit, npcParam, boss));
        }

        return result;
    }

    /// npc_param_id -> synthetic alias id (source-only phase/component bosses). Empty if the
    /// embedded resource is missing.
    private static List<(int NpcParamId, uint AliasId)> LoadSourceAliases()
    {
        var result = new List<(int, uint)>();
        var asm = System.Reflection.Assembly.GetExecutingAssembly();
        using var stream = asm.GetManifestResourceStream("boss_source_alias.csv");
        if (stream is null)
            return result;

        using var reader = new StreamReader(stream, Encoding.UTF8);
        var first = true;
        string? line;
        while ((line = reader.ReadLine()) is not null)
        {
            line = line.Trim();
            if (line.Length == 0)
                continue;
            if (first)
            {
                first = false;
                if (line.StartsWith("npc_param_id", StringComparison.OrdinalIgnoreCase))
                    continue;
            }

            // npc_param_id;model;alias_id;name_en
            var cols = line.Split(';');
            if (cols.Length < 3)
                continue;
            if (!int.TryParse(cols[0].Trim(), NumberStyles.Integer, CultureInfo.InvariantCulture, out var npc))
                continue;
            if (!uint.TryParse(cols[2].Trim(), out var aliasId))
                continue;
            result.Add((npc, aliasId));
        }

        return result;
    }

    private static Dictionary<uint, Placed> IndexPlacedByEntity(string mapDir)
    {
        var index = new Dictionary<uint, Placed>();
        var files = Directory.EnumerateFiles(mapDir, "m*.msb.dcx", SearchOption.AllDirectories);

        foreach (var file in files)
        {
            MSBE msb;
            try
            {
                msb = MSBE.Read(file);
            }
            catch (Exception e)
            {
                Console.Error.WriteLine($"warn: failed to read {Path.GetFileName(file)}: {e.Message}");
                continue;
            }

            foreach (var part in msb.Parts.GetEntries())
            {
                int charaInit;
                int npcParam;
                switch (part)
                {
                    case MSBE.Part.Enemy en:
                        charaInit = en.CharaInitID;
                        npcParam = en.NPCParamID;
                        break;
                    case MSBE.Part.DummyEnemy de:
                        charaInit = de.CharaInitID;
                        npcParam = de.NPCParamID;
                        break;
                    default:
                        continue;
                }
                if (part.EntityID == 0)
                    continue;

                var model = NormalizeModel(part.ModelName ?? part.Name);
                if (model is null)
                    continue;

                // Keep the first placement for an entity id (they are unique in practice).
                index.TryAdd(part.EntityID, new Placed(model, charaInit, npcParam));
            }
        }

        return index;
    }

    private static string? NormalizeModel(string? raw)
    {
        if (string.IsNullOrEmpty(raw))
            return null;
        var m = ChrModelRegex().Match(raw);
        return m.Success ? m.Value.ToLowerInvariant() : null;
    }
}
