using System.Globalization;
using System.Text;
using System.Text.RegularExpressions;
using SoulsFormats;

namespace ErChecksExtractor;

/// <summary>
/// Resolves enemy-randomizer boss placements for a modded seed by reading the mod's MSB map
/// files and matching each boss slot's placed enemy against the embedded <c>boss_slots.csv</c>
/// (generated offline from the randomizer's <c>diste</c> data).
///
/// Identity is resolved without the spoiler log:
/// 1. <c>NPCParamID</c> — unique for most bosses; TransplantEnemy keeps the source NPC.
///    Homonyms that share an NPCParam (Church / Village Bridge Night's Cavalry) stay distinct:
///    a slot that still has its vanilla NPC keeps itself, then leftover sources are assigned
///    to leftover placements.
/// 2. <c>CharaInitID</c> — disambiguates humanoids that share model <c>c0000</c>.
/// 3. Unique chr model — fallback when a model appears on only one slot.
///
/// Multi-boss companions are recreated by the randomizer with a fresh entity id (4xxxxxx).
/// Their vanilla slot id is gone, so they are recovered from the host fight's EMEVD and
/// written with that fight's defeat flag.
///
/// Emits <c>boss_swaps.toml</c> <c>[slots]</c>: per changed slot entity, the source slot entity
/// (or raw model when unresolved). Helper rows also carry <c>flag</c> when the companion moved.
/// </summary>
internal static partial class BossSwaps
{
    [GeneratedRegex(@"c\d{4}", RegexOptions.IgnoreCase)]
    private static partial Regex ChrModelRegex();

    private readonly record struct BossSlot(
        uint EntityId,
        string Map,
        uint DefeatFlag,
        int NpcParamId,
        int CharaInitId,
        string Model,
        bool Temp,
        bool Helper);

    private readonly record struct Placed(string Model, int CharaInitId, int NpcParamId);

    private const string HumanoidModel = "c0000";
    private const uint CreatedEntityMin = 4_000_000;
    private const uint CreatedEntityMax = 5_000_000;

    /// <summary>
    /// Reads the mod's map MSBs (sibling of regulation.bin) and writes boss_swaps.toml. When the
    /// mod ships no map/mapstudio folder (no enemy randomizer), deletes any boss_swaps.toml left by
    /// a previous seed so the overlay falls back to vanilla slots.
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

        var slots = LoadBossSlots();
        if (slots.Count == 0)
        {
            Console.Error.WriteLine("warn: embedded boss_slots.csv is empty; skipping boss swaps");
            return;
        }

        // Reverse indexes for identity resolution. Temp copies are not sources: the randomizer
        // duplicates the real Adula / Lansseax fight onto those slots. Homonyms that share an
        // NPCParam (Church vs Village Bridge Night's Cavalry) stay distinct and are assigned later.
        var sourcesByNpcParam = new Dictionary<int, List<uint>>();
        var helperSourcesByNpcParam = new Dictionary<int, List<uint>>();
        var entityByCharaInit = new Dictionary<int, uint>();
        var modelCounts = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        foreach (var s in slots.OrderBy(s => s.Temp ? 1 : 0).ThenBy(s => s.EntityId))
        {
            if (!s.Temp && s.NpcParamId > 0)
            {
                AddSource(sourcesByNpcParam, s.NpcParamId, s.EntityId);
                if (s.Helper)
                    AddSource(helperSourcesByNpcParam, s.NpcParamId, s.EntityId);
            }
            if (s.CharaInitId > 0)
                entityByCharaInit.TryAdd(s.CharaInitId, s.EntityId);
            if (s.Model.Length != 0 && s.Model != HumanoidModel)
            {
                modelCounts.TryGetValue(s.Model, out var n);
                modelCounts[s.Model] = n + 1;
            }
        }

        var entityByUniqueModel = new Dictionary<string, uint>(StringComparer.OrdinalIgnoreCase);
        foreach (var s in slots)
        {
            if (s.Model.Length == 0 || s.Model == HumanoidModel)
                continue;
            if (modelCounts.TryGetValue(s.Model, out var n) && n == 1)
                entityByUniqueModel.TryAdd(s.Model, s.EntityId);
        }

        var placedByEntity = IndexPlacedByEntity(mapDir);
        if (placedByEntity.Count == 0)
        {
            Console.Error.WriteLine($"warn: no enemy parts found under {mapDir}; skipping boss swaps");
            return;
        }

        uint ResolveFallback(Placed placed)
        {
            if (placed.CharaInitId > 0 && entityByCharaInit.TryGetValue(placed.CharaInitId, out var e1))
                return e1;
            return entityByUniqueModel.TryGetValue(placed.Model, out var e2) ? e2 : 0;
        }

        var sb = new StringBuilder();
        sb.AppendLine("# Generated by er_checks_extractor. Do not edit by hand.");
        sb.AppendLine($"regulation_sha256 = \"{regulationHash}\"");
        sb.AppendLine();
        sb.AppendLine("[slots]");

        var resolved = 0;
        var swapped = 0;
        var unresolved = 0;
        var written = 0;
        var helpersPresent = 0;
        var helpersMissing = 0;

        var slotById = slots.ToDictionary(s => s.EntityId);
        var probed = new List<(BossSlot Slot, Placed Placed)>();
        foreach (var slot in slots.OrderBy(s => s.EntityId))
        {
            if (slot.Helper)
                continue;

            // Skip maps the seed does not ship (e.g. DLC maps on a base-game-only seed).
            var mapFile = Path.Combine(mapDir, $"{slot.Map}.msb.dcx");
            if (!File.Exists(mapFile))
                continue;

            if (!placedByEntity.TryGetValue(slot.EntityId, out var placed))
                continue;

            resolved++;
            probed.Add((slot, placed));
        }

        // First pass: keep a slot on itself when the NPC still matches, otherwise take a unique
        // NPC / CharaInit / model. Shared NPCParams are deferred so two homonyms are not collapsed
        // onto the first source (Village Bridge Night's Cavalry would otherwise become the Church).
        var occupantBySlot = new Dictionary<uint, uint>();
        var ambiguous = new List<(uint SlotId, int NpcParamId)>();
        foreach (var (slot, placed) in probed)
        {
            if (slot.NpcParamId > 0 && placed.NpcParamId == slot.NpcParamId)
            {
                occupantBySlot[slot.EntityId] = slot.EntityId;
                continue;
            }
            if (placed.NpcParamId > 0
                && sourcesByNpcParam.TryGetValue(placed.NpcParamId, out var npcSources))
            {
                if (npcSources.Count == 1)
                {
                    occupantBySlot[slot.EntityId] = npcSources[0];
                    continue;
                }
                if (npcSources.Count > 1)
                {
                    ambiguous.Add((slot.EntityId, placed.NpcParamId));
                    continue;
                }
            }
            occupantBySlot[slot.EntityId] = ResolveFallback(placed);
        }

        var claimed = new HashSet<uint>(occupantBySlot.Values.Where(v => v != 0));
        foreach (var group in ambiguous.GroupBy(a => a.NpcParamId))
        {
            sourcesByNpcParam.TryGetValue(group.Key, out var npcSources);
            npcSources ??= new List<uint>();
            var freeSources = npcSources.Where(id => !claimed.Contains(id)).OrderBy(id => id).ToList();
            var freeSlots = group.Select(a => a.SlotId).OrderBy(id => id).ToList();
            for (var i = 0; i < freeSlots.Count; i++)
            {
                uint source;
                if (i < freeSources.Count)
                    source = freeSources[i];
                else
                    source = npcSources.Count > 0 ? npcSources[0] : 0;
                occupantBySlot[freeSlots[i]] = source;
                if (source != 0)
                    claimed.Add(source);
            }
        }

        foreach (var (slot, placed) in probed)
        {
            occupantBySlot.TryGetValue(slot.EntityId, out var sourceEntity);
            // Owner+helper pairs can share an NPCParam (e.g. Demi-Human Chief duo). The first pass
            // already keeps a slot on itself when the placed NPC matches its vanilla row.
            var matchesSlotNpc =
                slot.NpcParamId > 0 && placed.NpcParamId == slot.NpcParamId;
            var isSame =
                matchesSlotNpc
                || (sourceEntity != 0
                    ? sourceEntity == slot.EntityId
                    : string.Equals(placed.Model, slot.Model, StringComparison.OrdinalIgnoreCase)
                        && placed.CharaInitId == slot.CharaInitId
                        && placed.NpcParamId == slot.NpcParamId);

            if (isSame)
                continue;

            swapped++;
            written++;
            if (sourceEntity != 0)
            {
                sb.AppendLine($"{slot.EntityId} = {{ boss = {sourceEntity} }}");
            }
            else
            {
                unresolved++;
                sb.AppendLine($"{slot.EntityId} = {{ model = \"{placed.Model}\" }}");
            }
        }

        // Where each non-temp source boss was placed. Temp copies duplicate the real fight.
        var targetBySource = new Dictionary<uint, BossSlot>();
        foreach (var slot in slots)
        {
            if (slot.Helper || slot.Temp)
                continue;
            if (!occupantBySlot.TryGetValue(slot.EntityId, out var source) || source == 0)
            {
                if (placedByEntity.ContainsKey(slot.EntityId))
                    source = slot.EntityId;
                else
                    continue;
            }
            targetBySource.TryAdd(source, slot);
        }

        var helpersByOwner = new Dictionary<uint, List<BossSlot>>();
        foreach (var helper in slots.Where(s => s.Helper).OrderBy(s => s.EntityId))
        {
            var owner = slots.FirstOrDefault(s =>
                !s.Helper && s.Map == helper.Map && s.DefeatFlag == helper.DefeatFlag);
            if (owner.EntityId == 0)
                continue;
            if (!helpersByOwner.TryGetValue(owner.EntityId, out var list))
            {
                list = new List<BossSlot>();
                helpersByOwner[owner.EntityId] = list;
            }
            list.Add(helper);
        }

        var clonesByHost = IndexCreatedEntitiesByHost(modRoot, slotById.Keys);

        foreach (var helper in slots.Where(s => s.Helper).OrderBy(s => s.EntityId))
        {
            Placed placed;
            uint defeatFlag = helper.DefeatFlag;
            if (placedByEntity.TryGetValue(helper.EntityId, out placed))
            {
                resolved++;
            }
            else if (!TryFindRelocatedHelper(
                helper,
                slots,
                helpersByOwner,
                targetBySource,
                clonesByHost,
                placedByEntity,
                helperSourcesByNpcParam,
                out placed,
                out defeatFlag))
            {
                helpersMissing++;
                continue;
            }
            else
            {
                resolved++;
            }

            var sourceEntity = ResolveHelperSource(
                helper,
                placed,
                helperSourcesByNpcParam,
                sourcesByNpcParam,
                ResolveFallback);
            var matchesSlotNpc = helper.NpcParamId > 0 && placed.NpcParamId == helper.NpcParamId;
            var isSame = matchesSlotNpc || sourceEntity == helper.EntityId;
            var flagSuffix = defeatFlag != helper.DefeatFlag ? $", flag = {defeatFlag}" : "";

            // Helper presence marker: F10 only lists helpers that appear in [slots] when a seed
            // mapping is loaded (absent companion => no row, so solo replacements stay hidden).
            written++;
            helpersPresent++;
            if (isSame)
            {
                sb.AppendLine($"{helper.EntityId} = {{ boss = {helper.EntityId}{flagSuffix} }}");
                continue;
            }

            swapped++;
            if (sourceEntity != 0)
            {
                sb.AppendLine($"{helper.EntityId} = {{ boss = {sourceEntity}{flagSuffix} }}");
            }
            else
            {
                unresolved++;
                sb.AppendLine($"{helper.EntityId} = {{ model = \"{placed.Model}\"{flagSuffix} }}");
            }
        }

        var full = Path.GetFullPath(outPath);
        File.WriteAllText(full, sb.ToString());
        Console.WriteLine(
            $"Wrote {full}: {resolved} slots probed, {written} written "
                + $"({swapped - unresolved} swapped named, {unresolved} model-only; "
                + $"{helpersPresent} helpers present, {helpersMissing} helpers absent) "
                + $"of {slots.Count} slots.");
    }

    private static void AddSource(Dictionary<int, List<uint>> index, int npcParam, uint entityId)
    {
        if (!index.TryGetValue(npcParam, out var ids))
        {
            ids = new List<uint>();
            index[npcParam] = ids;
        }
        if (!ids.Contains(entityId))
            ids.Add(entityId);
    }

    private static uint ResolveHelperSource(
        BossSlot helper,
        Placed placed,
        Dictionary<int, List<uint>> helperSourcesByNpcParam,
        Dictionary<int, List<uint>> sourcesByNpcParam,
        Func<Placed, uint> resolveFallback)
    {
        if (helper.NpcParamId > 0 && placed.NpcParamId == helper.NpcParamId)
            return helper.EntityId;

        // Prefer companion identities: Demi-Human Chief owner and helper share an NPCParam.
        if (placed.NpcParamId > 0
            && helperSourcesByNpcParam.TryGetValue(placed.NpcParamId, out var helperSources)
            && helperSources.Count > 0)
        {
            return helperSources.Count == 1 ? helperSources[0] : helperSources.OrderBy(id => id).First();
        }

        if (placed.NpcParamId > 0
            && sourcesByNpcParam.TryGetValue(placed.NpcParamId, out var npcSources)
            && npcSources.Count == 1)
        {
            return npcSources[0];
        }

        return resolveFallback(placed);
    }

    private static bool TryFindRelocatedHelper(
        BossSlot helper,
        List<BossSlot> slots,
        Dictionary<uint, List<BossSlot>> helpersByOwner,
        Dictionary<uint, BossSlot> targetBySource,
        Dictionary<uint, List<uint>> clonesByHost,
        Dictionary<uint, Placed> placedByEntity,
        Dictionary<int, List<uint>> helperSourcesByNpcParam,
        out Placed placed,
        out uint defeatFlag)
    {
        placed = default;
        defeatFlag = helper.DefeatFlag;

        var owner = slots.FirstOrDefault(s =>
            !s.Helper && s.Map == helper.Map && s.DefeatFlag == helper.DefeatFlag);
        if (owner.EntityId == 0 || !targetBySource.TryGetValue(owner.EntityId, out var host))
            return false;
        if (!helpersByOwner.TryGetValue(owner.EntityId, out var siblings))
            return false;
        if (!clonesByHost.TryGetValue(host.EntityId, out var created))
            return false;

        var helperClones = created
            .Where(id => placedByEntity.TryGetValue(id, out var body) && IsHelperBody(body, helperSourcesByNpcParam))
            .Distinct()
            .OrderBy(id => id)
            .ToList();
        var index = siblings.FindIndex(s => s.EntityId == helper.EntityId);
        if (index < 0 || index >= helperClones.Count)
            return false;

        placed = placedByEntity[helperClones[index]];
        defeatFlag = host.DefeatFlag;
        return true;
    }

    private static bool IsHelperBody(Placed placed, Dictionary<int, List<uint>> helperSourcesByNpcParam) =>
        placed.NpcParamId > 0 && helperSourcesByNpcParam.ContainsKey(placed.NpcParamId);

    /// <summary>
    /// Randomizer-created entities (4xxxxxx) co-mentioned with a boss slot in the same EMEVD event.
    /// Fire Giant's MSB map and event map differ, so every shipped event file is scanned.
    /// </summary>
    private static Dictionary<uint, List<uint>> IndexCreatedEntitiesByHost(
        string modRoot,
        IEnumerable<uint> hostIds)
    {
        var hosts = hostIds.ToHashSet();
        var result = new Dictionary<uint, List<uint>>();
        var eventDir = Path.Combine(modRoot, "event");
        if (!Directory.Exists(eventDir))
        {
            Console.Error.WriteLine($"warn: no event folder under {modRoot}; relocated companions cannot be resolved");
            return result;
        }

        foreach (var file in Directory.EnumerateFiles(eventDir, "*.emevd.dcx", SearchOption.AllDirectories))
        {
            EMEVD emevd;
            try
            {
                emevd = EMEVD.Read(file);
            }
            catch (Exception e)
            {
                Console.Error.WriteLine($"warn: failed to read {Path.GetFileName(file)}: {e.Message}");
                continue;
            }

            foreach (var ev in emevd.Events)
            {
                var mentionedHosts = new HashSet<uint>();
                var created = new HashSet<uint>();
                foreach (var ins in ev.Instructions)
                {
                    var bytes = ins.ArgData;
                    if (bytes is null)
                        continue;
                    for (var i = 0; i + 4 <= bytes.Length; i += 4)
                    {
                        var value = BitConverter.ToUInt32(bytes, i);
                        if (hosts.Contains(value))
                            mentionedHosts.Add(value);
                        else if (value >= CreatedEntityMin && value < CreatedEntityMax)
                            created.Add(value);
                    }
                }

                if (mentionedHosts.Count == 0 || created.Count == 0)
                    continue;

                foreach (var host in mentionedHosts)
                {
                    if (!result.TryGetValue(host, out var list))
                    {
                        list = new List<uint>();
                        result[host] = list;
                    }
                    foreach (var id in created)
                    {
                        if (!list.Contains(id))
                            list.Add(id);
                    }
                }
            }
        }

        return result;
    }

    private static List<BossSlot> LoadBossSlots()
    {
        var result = new List<BossSlot>();
        var asm = System.Reflection.Assembly.GetExecutingAssembly();
        using var stream = asm.GetManifestResourceStream("boss_slots.csv");
        if (stream is null)
        {
            Console.Error.WriteLine("warn: embedded boss_slots.csv resource is missing");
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
                if (line.StartsWith("entity_id", StringComparison.OrdinalIgnoreCase))
                    continue;
            }

            // entity_id;map;defeat_flag;npc_param_id;chara_init_id;model;temp[;helper]
            var cols = line.Split(';');
            if (cols.Length < 7)
                continue;
            if (!uint.TryParse(cols[0].Trim(), out var entityId))
                continue;
            var map = cols[1].Trim();
            if (!uint.TryParse(cols[2].Trim(), out var defeatFlag))
                continue;
            if (!int.TryParse(cols[3].Trim(), NumberStyles.Integer, CultureInfo.InvariantCulture, out var npcParam))
                npcParam = -1;
            if (!int.TryParse(cols[4].Trim(), NumberStyles.Integer, CultureInfo.InvariantCulture, out var charaInit))
                charaInit = -1;
            var model = cols[5].Trim();
            var temp = cols[6].Trim() == "1";
            var helper = cols.Length >= 8 && cols[7].Trim() == "1";
            result.Add(new BossSlot(entityId, map, defeatFlag, npcParam, charaInit, model, temp, helper));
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
