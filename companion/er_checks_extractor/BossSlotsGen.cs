using System.Globalization;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using SoulsFormats;

namespace ErChecksExtractor;

/// <summary>
/// Offline generator: builds <c>boss_slots.csv</c> from the randomizer's <c>diste</c> data
/// (<c>Base/enemy.txt</c>, <c>Messages/fr.enemy.json</c>, <c>Vanilla/*.msb.dcx</c>) plus the
/// overlay checklist so every tracked arena is covered (Patches is Class None in enemy.txt).
/// </summary>
internal static partial class BossSlotsGen
{
    private static readonly HashSet<string> BossClasses = new(StringComparer.OrdinalIgnoreCase)
    {
        "Boss",
        "MinorBoss",
        "Miniboss",
        "NightMiniboss",
        "DragonMiniboss",
        "Evergaol",
    };

    [GeneratedRegex(@"c\d{4}", RegexOptions.IgnoreCase)]
    private static partial Regex ChrModelRegex();

    private sealed class EnemyEntry
    {
        public uint Id;
        public string Map = "";
        public string Name = "";
        public string Class = "";
        public uint? NextPhase;
        public uint? DefeatFlag;
        public uint? OwnedBy;
        public string Key = "";
        public string Tags = "";
        public string[] TagList => Tags.Split(' ', StringSplitOptions.RemoveEmptyEntries);
        public bool Temp => TagList.Any(t => t.Equals("temp", StringComparison.OrdinalIgnoreCase));
        public bool HasTag(string tag) =>
            TagList.Any(t => t.Equals(tag, StringComparison.OrdinalIgnoreCase));
    }

    private readonly record struct SlotRow(
        uint EntityId,
        string Map,
        uint DefeatFlag,
        int NpcParamId,
        int CharaInitId,
        string Model,
        bool Temp,
        bool Helper,
        string NameEn,
        string NameFr);

    public static int Run(string[] args)
    {
        // --gen-boss-slots <diste> <tables_dir> [oodle_dir]
        // Writes tables/boss_slots.csv (technical) + tables/{en,fr}/boss_slots.toml (names).
        if (args.Length < 3)
        {
            Console.Error.WriteLine(
                "Usage: er_checks_extractor --gen-boss-slots <diste> <tables_dir> [oodle_dir]");
            return 1;
        }

        var diste = Path.GetFullPath(args[1]);
        var tablesDir = Path.GetFullPath(args[2]);
        var oodleDir = args.Length > 3 ? args[3] : null;

        var enemyTxt = Path.Combine(diste, "Base", "enemy.txt");
        var frJson = Path.Combine(diste, "Messages", "fr.enemy.json");
        var vanillaDir = Path.Combine(diste, "Vanilla");
        var checklistPath = Path.Combine(tablesDir, "en", "bosses.toml");
        var outCsv = Path.Combine(tablesDir, "boss_slots.csv");
        var outEn = Path.Combine(tablesDir, "en", "boss_slots.toml");
        var outFr = Path.Combine(tablesDir, "fr", "boss_slots.toml");

        if (!File.Exists(enemyTxt))
        {
            Console.Error.WriteLine($"Missing {enemyTxt}");
            return 1;
        }
        if (!File.Exists(frJson))
        {
            Console.Error.WriteLine($"Missing {frJson}");
            return 1;
        }
        if (!Directory.Exists(vanillaDir))
        {
            Console.Error.WriteLine($"Missing {vanillaDir}");
            return 1;
        }
        if (!File.Exists(checklistPath))
        {
            Console.Error.WriteLine($"Missing {checklistPath}");
            return 1;
        }

        if (!EnsureOodleForGen(vanillaDir, oodleDir))
        {
            Console.Error.WriteLine(
                "Could not locate oo2core_*.dll (needed to decompress Vanilla MSB). "
                    + "Pass the game / randomizer directory as the 3rd argument.");
            return 3;
        }

        var enemies = ParseEnemyTxt(enemyTxt);
        var byId = enemies.ToDictionary(e => e.Id);

        var bossSlots = enemies
            .Where(e => BossClasses.Contains(e.Class))
            .Select(e => BuildSlot(e, byId))
            .ToList();

        if (bossSlots.Count != 218)
        {
            Console.Error.WriteLine(
                $"error: expected 218 boss-class slots, got {bossSlots.Count}");
            return 2;
        }

        // Multi-boss companions (mainhelper): track as distinct F10 identities, killed via the
        // owner's DefeatFlag. Excludes noplace/immortal helpers (phase bodies, unkillable clones)
        // and nameless Godskin Duo bodies that have no Important.Key.
        var helperSlots = new List<SlotDraft>();
        var skippedHelpers = 0;
        foreach (var e in enemies.Where(IsTrackableMainHelper))
        {
            if (string.IsNullOrWhiteSpace(e.Key))
            {
                skippedHelpers++;
                Console.Error.WriteLine(
                    $"warn: skipping mainhelper {e.Id} ({e.Name}) — no display name");
                continue;
            }
            if (e.OwnedBy is not uint ownerId || !byId.TryGetValue(ownerId, out var owner))
            {
                skippedHelpers++;
                Console.Error.WriteLine(
                    $"warn: skipping mainhelper {e.Id} ({e.Key}) — OwnedBy missing/unresolved");
                continue;
            }
            try
            {
                helperSlots.Add(BuildHelperSlot(e, owner, byId));
            }
            catch (Exception ex)
            {
                skippedHelpers++;
                Console.Error.WriteLine(
                    $"warn: skipping mainhelper {e.Id} ({e.Key}): {ex.Message}");
            }
        }

        var slots = bossSlots.Concat(helperSlots).ToList();
        Console.WriteLine(
            $"info: {bossSlots.Count} boss-class + {helperSlots.Count} mainhelper slots"
                + (skippedHelpers > 0 ? $" ({skippedHelpers} helpers skipped)" : ""));

        var frNames = LoadFrBossNames(frJson);
        var checklistFlags = ParseChecklistFlags(checklistPath);

        // Fill NPC / CharaInit / model from vanilla MSB, and localize names.
        var placedCache = new Dictionary<string, Dictionary<uint, (string Model, int Chara, int Npc)>>(
            StringComparer.OrdinalIgnoreCase);
        var rows = new List<SlotRow>(slots.Count + 4);
        var missingMsb = 0;
        var missingFr = 0;

        foreach (var slot in slots)
        {
            var (model, chara, npc) = LookupVanilla(slot.Map, slot.EntityId, vanillaDir, placedCache);
            if (model.Length == 0 && npc <= 0 && chara <= 0)
                missingMsb++;

            var nameEn = slot.Key;
            if (string.IsNullOrWhiteSpace(nameEn))
            {
                Console.Error.WriteLine($"error: slot {slot.EntityId} has no English name");
                return 2;
            }
            if (!frNames.TryGetValue(nameEn, out var nameFr) || string.IsNullOrWhiteSpace(nameFr))
            {
                missingFr++;
                nameFr = nameEn;
                Console.Error.WriteLine($"warn: no FR translation for '{nameEn}'");
            }

            rows.Add(new SlotRow(
                slot.EntityId,
                slot.Map,
                slot.DefeatFlag,
                npc,
                chara,
                model,
                slot.Temp,
                slot.Helper,
                nameEn,
                nameFr));
        }

        LabelHomonymPhases(rows, enemies);

        // Checklist coverage: every flag_id must match a defeat_flag or entity_id.
        var covered = new HashSet<uint>();
        foreach (var r in rows)
        {
            covered.Add(r.DefeatFlag);
            covered.Add(r.EntityId);
        }

        foreach (var flag in checklistFlags.OrderBy(f => f))
        {
            if (covered.Contains(flag))
            {
                // Known mismatch: Fire Giant checklist/Smithbox use 1052520800, rando DefeatFlag is 1252520800.
                var matching = rows.FirstOrDefault(r => r.EntityId == flag && r.DefeatFlag != flag);
                if (matching.EntityId != 0)
                {
                    Console.WriteLine(
                        $"info: checklist flag {flag} matches entity {matching.EntityId} "
                            + $"but rando DefeatFlag is {matching.DefeatFlag} (keeping rando flag)");
                }
                continue;
            }

            // Fixed slot (Patches): Class None, never moved by the enemy randomizer.
            if (!byId.TryGetValue(flag, out var entry))
            {
                Console.Error.WriteLine(
                    $"error: checklist flag {flag} is not covered and has no enemy.txt entry");
                return 2;
            }

            var (model, chara, npc) = LookupVanilla(entry.Map, entry.Id, vanillaDir, placedCache);
            var nameEn = string.IsNullOrWhiteSpace(entry.Key) ? $"flag_{flag}" : entry.Key;
            if (!frNames.TryGetValue(nameEn, out var nameFr) || string.IsNullOrWhiteSpace(nameFr))
                nameFr = nameEn;

            var defeat = entry.DefeatFlag ?? flag;
            rows.Add(new SlotRow(
                entry.Id,
                entry.Map,
                defeat,
                npc,
                chara,
                model,
                entry.Temp,
                Helper: false,
                nameEn,
                nameFr));
            covered.Add(entry.Id);
            covered.Add(defeat);
            Console.WriteLine(
                $"info: added fixed checklist slot {entry.Id} ({nameEn}) defeat_flag={defeat}");
        }

        // NPCParam uniqueness: same NPC must not map to two different English names.
        var npcToName = new Dictionary<int, string>();
        foreach (var r in rows.Where(r => r.NpcParamId > 0))
        {
            if (npcToName.TryGetValue(r.NpcParamId, out var existing)
                && !string.Equals(existing, r.NameEn, StringComparison.Ordinal))
            {
                Console.Error.WriteLine(
                    $"error: NPCParam {r.NpcParamId} maps to both '{existing}' and '{r.NameEn}'");
                return 2;
            }
            npcToName[r.NpcParamId] = r.NameEn;
        }

        if (missingMsb > 0)
            Console.Error.WriteLine($"warn: {missingMsb} slots missing vanilla MSB placement");
        if (missingFr > 0)
            Console.Error.WriteLine($"warn: {missingFr} slots fell back to English for FR");

        rows = rows.OrderBy(r => r.EntityId).ToList();
        Directory.CreateDirectory(Path.Combine(tablesDir, "en"));
        Directory.CreateDirectory(Path.Combine(tablesDir, "fr"));
        WriteCsv(outCsv, rows);
        WriteNamesToml(outEn, rows, fr: false);
        WriteNamesToml(outFr, rows, fr: true);
        Console.WriteLine(
            $"Wrote {outCsv}: {rows.Count} slots "
                + $"({rows.Count(r => r.Temp)} temp, {rows.Count(r => r.Helper)} helpers, "
                + $"{rows.Count(r => r.NpcParamId > 0)} with NPCParam).");
        Console.WriteLine($"Wrote {outEn} and {outFr} (localized names).");
        return 0;
    }

    private sealed class SlotDraft
    {
        public uint EntityId;
        public string Map = "";
        public uint DefeatFlag;
        public string Key = "";
        public bool Temp;
        public bool Helper;
    }

    /// <summary>
    /// Multi-boss companions worth listing on F10: healthbar helpers that the swapboss option can
    /// reshuffle (and the few non-swappable mainhelpers with the same shape).
    /// </summary>
    private static bool IsTrackableMainHelper(EnemyEntry e) =>
        e.Class.Equals("Helper", StringComparison.OrdinalIgnoreCase)
        && e.HasTag("mainhelper")
        && !e.HasTag("noplace")
        && !e.HasTag("immortal");

    /// <summary>
    /// The randomizer places each phase of a multi-phase boss as an independent boss (Rennala 1 can
    /// land in one arena and Rennala 2 in another), so F10 lists one row per phase. When both phases
    /// share a display name (Rennala, Fire Giant), suffix them so the two rows can be told apart.
    /// Phases with distinct names (Radagon / Elden Beast) are left untouched. Each language is
    /// checked on its own. ER phase chains have two entries: the one with NextPhase is phase 1.
    /// </summary>
    private static void LabelHomonymPhases(List<SlotRow> rows, List<EnemyEntry> enemies)
    {
        var index = new Dictionary<uint, int>();
        for (var i = 0; i < rows.Count; i++)
            index[rows[i].EntityId] = i;

        foreach (var e in enemies)
        {
            if (e.NextPhase is not uint next
                || !index.TryGetValue(e.Id, out var i1)
                || !index.TryGetValue(next, out var i2))
                continue;

            var first = rows[i1];
            var second = rows[i2];
            if (string.Equals(first.NameEn, second.NameEn, StringComparison.Ordinal))
            {
                first = first with { NameEn = $"{first.NameEn} (phase 1)" };
                second = second with { NameEn = $"{second.NameEn} (phase 2)" };
            }
            if (string.Equals(first.NameFr, second.NameFr, StringComparison.Ordinal))
            {
                first = first with { NameFr = $"{first.NameFr} (phase 1)" };
                second = second with { NameFr = $"{second.NameFr} (phase 2)" };
            }
            rows[i1] = first;
            rows[i2] = second;
        }
    }

    private static SlotDraft BuildSlot(EnemyEntry e, Dictionary<uint, EnemyEntry> byId)
    {
        var defeat = ResolveFinalDefeatFlag(e, byId)
            ?? throw new InvalidOperationException($"slot {e.Id} has no DefeatFlag via NextPhase");

        return new SlotDraft
        {
            EntityId = e.Id,
            Map = e.Map,
            DefeatFlag = defeat,
            Key = e.Key,
            Temp = e.Temp,
            Helper = false,
        };
    }

    /// <summary>
    /// Helper slots share the owner's final DefeatFlag (helpers have none of their own).
    /// </summary>
    private static SlotDraft BuildHelperSlot(
        EnemyEntry helper,
        EnemyEntry owner,
        Dictionary<uint, EnemyEntry> byId)
    {
        var defeat = ResolveFinalDefeatFlag(owner, byId)
            ?? throw new InvalidOperationException(
                $"helper {helper.Id} owner {owner.Id} has no DefeatFlag via NextPhase");

        return new SlotDraft
        {
            EntityId = helper.Id,
            Map = helper.Map,
            DefeatFlag = defeat,
            Key = helper.Key,
            Temp = helper.Temp,
            Helper = true,
        };
    }

    private static uint? ResolveFinalDefeatFlag(EnemyEntry e, Dictionary<uint, EnemyEntry> byId)
    {
        var final = e;
        var guard = 0;
        while (final.NextPhase is uint next)
        {
            if (!byId.TryGetValue(next, out var nxt))
                break;
            final = nxt;
            if (++guard > 8)
                break;
        }
        return final.DefeatFlag;
    }

    private static List<EnemyEntry> ParseEnemyTxt(string path)
    {
        var result = new List<EnemyEntry>();
        EnemyEntry? cur = null;
        var inNames = false;

        void Flush()
        {
            if (cur is not null && cur.Id != 0)
                result.Add(cur);
            cur = null;
            inNames = false;
        }

        foreach (var raw in File.ReadLines(path))
        {
            if (raw.StartsWith("- ID:", StringComparison.Ordinal))
            {
                Flush();
                cur = new EnemyEntry();
                if (uint.TryParse(raw["- ID:".Length..].Trim(), out var id))
                    cur.Id = id;
                continue;
            }
            if (cur is null)
                continue;

            if (raw.StartsWith("  ", StringComparison.Ordinal) && !raw.StartsWith("    ", StringComparison.Ordinal))
                inNames = false;

            if (raw.StartsWith("  Map:", StringComparison.Ordinal))
                cur.Map = raw["  Map:".Length..].Trim();
            else if (raw.StartsWith("  Class:", StringComparison.Ordinal))
                cur.Class = raw["  Class:".Length..].Trim();
            else if (raw.StartsWith("  Name:", StringComparison.Ordinal) && cur.Name.Length == 0)
                cur.Name = raw["  Name:".Length..].Trim();
            else if (raw.StartsWith("  NextPhase:", StringComparison.Ordinal)
                     && uint.TryParse(raw["  NextPhase:".Length..].Trim(), out var np))
                cur.NextPhase = np;
            else if (raw.StartsWith("  DefeatFlag:", StringComparison.Ordinal)
                     && uint.TryParse(raw["  DefeatFlag:".Length..].Trim(), out var df))
                cur.DefeatFlag = df;
            else if (raw.StartsWith("  OwnedBy:", StringComparison.Ordinal)
                     && uint.TryParse(raw["  OwnedBy:".Length..].Trim(), out var ob))
                cur.OwnedBy = ob;
            else if (raw.StartsWith("  Tags:", StringComparison.Ordinal))
                cur.Tags = raw["  Tags:".Length..].Trim();
            else if (raw.StartsWith("  Important:", StringComparison.Ordinal)
                     || raw.TrimStart().StartsWith("Names:", StringComparison.Ordinal))
                inNames = true;
            else if (inNames && raw.TrimStart().StartsWith("Key:", StringComparison.Ordinal))
            {
                var keyLine = raw.TrimStart()["Key:".Length..].Trim();
                if (cur.Key.Length == 0)
                    cur.Key = keyLine;
            }
            else if (raw.StartsWith("  ExtraName:", StringComparison.Ordinal) && cur.Key.Length == 0)
            {
                var extra = raw["  ExtraName:".Length..].Trim();
                if (extra.Length > 0)
                    cur.Key = extra;
            }
        }
        Flush();
        return result;
    }

    private static Dictionary<string, string> LoadFrBossNames(string path)
    {
        using var doc = JsonDocument.Parse(File.ReadAllText(path));
        var result = new Dictionary<string, string>(StringComparer.Ordinal);
        if (!doc.RootElement.TryGetProperty("boss_names", out var arr))
            return result;
        foreach (var entry in arr.EnumerateArray())
        {
            if (!entry.TryGetProperty("base", out var bas)
                || !entry.TryGetProperty("translated", out var tr))
                continue;
            if (!bas.TryGetProperty("key", out var baseKey)
                || !tr.TryGetProperty("key", out var trKey))
                continue;
            var en = baseKey.GetString();
            var fr = trKey.GetString();
            if (!string.IsNullOrWhiteSpace(en) && !string.IsNullOrWhiteSpace(fr))
                result[en] = fr;
        }
        return result;
    }

    private static List<uint> ParseChecklistFlags(string path)
    {
        var result = new List<uint>();
        foreach (var raw in File.ReadLines(path))
        {
            var line = raw.Trim();
            if (!line.StartsWith("flag_id", StringComparison.OrdinalIgnoreCase))
                continue;
            var eq = line.IndexOf('=');
            if (eq < 0)
                continue;
            var val = line[(eq + 1)..].Trim();
            if (uint.TryParse(val, out var flag))
                result.Add(flag);
        }
        return result;
    }

    private static (string Model, int Chara, int Npc) LookupVanilla(
        string map,
        uint entityId,
        string vanillaDir,
        Dictionary<string, Dictionary<uint, (string Model, int Chara, int Npc)>> cache)
    {
        if (string.IsNullOrWhiteSpace(map))
            return ("", -1, -1);

        if (!cache.TryGetValue(map, out var index))
        {
            index = LoadVanillaMap(map, vanillaDir);
            cache[map] = index;
        }

        return index.TryGetValue(entityId, out var placed) ? placed : ("", -1, -1);
    }

    private static Dictionary<uint, (string Model, int Chara, int Npc)> LoadVanillaMap(
        string map,
        string vanillaDir)
    {
        var index = new Dictionary<uint, (string, int, int)>();
        var path = Path.Combine(vanillaDir, $"{map}.msb.dcx");
        if (!File.Exists(path))
        {
            Console.Error.WriteLine($"warn: missing vanilla MSB {path}");
            return index;
        }

        MSBE msb;
        try
        {
            msb = MSBE.Read(path);
        }
        catch (Exception e)
        {
            Console.Error.WriteLine($"warn: failed to read {path}: {e.Message}");
            return index;
        }

        foreach (var part in msb.Parts.GetEntries())
        {
            int chara;
            int npc;
            switch (part)
            {
                case MSBE.Part.Enemy en:
                    chara = en.CharaInitID;
                    npc = en.NPCParamID;
                    break;
                case MSBE.Part.DummyEnemy de:
                    chara = de.CharaInitID;
                    npc = de.NPCParamID;
                    break;
                default:
                    continue;
            }
            if (part.EntityID == 0)
                continue;
            var model = NormalizeModel(part.ModelName ?? part.Name) ?? "";
            index.TryAdd(part.EntityID, (model, chara, npc));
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

    private static void WriteCsv(string path, List<SlotRow> rows)
    {
        var sb = new StringBuilder();
        sb.Append("entity_id;map;defeat_flag;npc_param_id;chara_init_id;model;temp;helper\r\n");
        foreach (var r in rows)
        {
            sb.Append(r.EntityId.ToString(CultureInfo.InvariantCulture));
            sb.Append(';');
            sb.Append(r.Map);
            sb.Append(';');
            sb.Append(r.DefeatFlag.ToString(CultureInfo.InvariantCulture));
            sb.Append(';');
            sb.Append(r.NpcParamId.ToString(CultureInfo.InvariantCulture));
            sb.Append(';');
            sb.Append(r.CharaInitId.ToString(CultureInfo.InvariantCulture));
            sb.Append(';');
            sb.Append(r.Model);
            sb.Append(';');
            sb.Append(r.Temp ? '1' : '0');
            sb.Append(';');
            sb.Append(r.Helper ? '1' : '0');
            sb.Append("\r\n");
        }
        File.WriteAllText(path, sb.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
    }

    private static void WriteNamesToml(string path, List<SlotRow> rows, bool fr)
    {
        var sb = new StringBuilder();
        if (fr)
        {
            sb.Append("# Noms d'affichage des slots boss pour le panneau des vrais boss (F10). Clé = entity id MSB.\n");
            sb.Append("# Généré par er_checks_extractor --gen-boss-slots ; traduire / ajouter des locales à la main.\n");
            sb.Append("# Supprimez un bloc [[slot]] pour masquer cet emplacement dans F10 (rechargé à chaud ~2 s).\n");
            sb.Append("# Retirer une entrée ne laisse plus de case vide : la ligne disparaît du panneau.\n");
        }
        else
        {
            sb.Append("# Boss slot display names for the real-boss panel (F10). Keyed by MSB entity id.\n");
            sb.Append("# Generated by er_checks_extractor --gen-boss-slots; translate or add locales by hand.\n");
            sb.Append("# Delete a [[slot]] block to hide that emplacement from F10 (hot-reloaded ~every 2s).\n");
            sb.Append("# Removing an entry no longer leaves an empty row — the line disappears from the panel.\n");
        }
        sb.Append('\n');
        foreach (var r in rows)
        {
            var name = fr ? r.NameFr : r.NameEn;
            sb.Append("[[slot]]\n");
            sb.Append(CultureInfo.InvariantCulture, $"id = {r.EntityId}\n");
            sb.Append(CultureInfo.InvariantCulture, $"name = \"\"\"{name}\"\"\"\n");
            sb.Append('\n');
        }
        File.WriteAllText(path, sb.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
    }

    private static bool EnsureOodleForGen(string regulationDir, string? explicitDir)
    {
        var exeDir = AppContext.BaseDirectory;
        if (Directory.GetFiles(exeDir, "oo2core_*.dll").Length == 0)
        {
            foreach (var dir in CandidateDirs(regulationDir, explicitDir))
            {
                if (!Directory.Exists(dir))
                    continue;
                var src = Directory.GetFiles(dir, "oo2core_*.dll").FirstOrDefault();
                if (src is not null)
                {
                    File.Copy(src, Path.Combine(exeDir, Path.GetFileName(src)), overwrite: true);
                    break;
                }
            }
        }
        if (Directory.GetFiles(exeDir, "oo2core_*.dll").Length == 0)
            return false;
        Directory.SetCurrentDirectory(exeDir);
        return true;
    }

    private static IEnumerable<string> CandidateDirs(string regulationDir, string? explicitDir)
    {
        yield return AppContext.BaseDirectory;
        if (!string.IsNullOrWhiteSpace(explicitDir))
            yield return explicitDir;
        var dir = new DirectoryInfo(regulationDir);
        while (dir is not null)
        {
            yield return dir.FullName;
            dir = dir.Parent;
        }
    }
}
