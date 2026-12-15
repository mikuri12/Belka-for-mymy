p: let
      fallback = "ATTR_TAIL";
      pkgName = if builtins.hasAttr "pname" p && p.pname != null then p.pname
        else if builtins.hasAttr "name" p && p.name != null then (builtins.parseDrvName p.name).name
        else fallback;
      pkgVersion = if builtins.hasAttr "version" p && p.version != null then p.version else "unknown";
      meta = if builtins.hasAttr "meta" p && p.meta != null then p.meta else {};
      pkgMain = if builtins.hasAttr "mainProgram" meta && meta.mainProgram != null
        then meta.mainProgram else pkgName;
      outputName = if builtins.hasAttr "outputName" p && p.outputName != null then p.outputName else "out";
      installableOutputs = if builtins.hasAttr "outputsToInstall" meta && meta.outputsToInstall != null
        then meta.outputsToInstall else [outputName];
      selected = builtins.filter (o: !(builtins.elem o ["man" "doc" "dev" "debug"])) installableOutputs;
      ordered = if builtins.elem "bin" selected
        then ["bin"] ++ builtins.filter (o: o != "bin") selected else selected;
      outputs = map (o: p.${o}.outPath) ordered;
     in if builtins.typeOf p == "set" && builtins.hasAttr "type" p && p.type == "derivation"
        then { version = pkgVersion; name = pkgName; main = pkgMain; outputs = outputs; }
       else throw ("belka-nix: " + fallback + " no es una derivación de Nix")
