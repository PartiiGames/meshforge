//! `import_gltf`: every node arrives under its own name.

use super::anim_cmd::NamedTarget;
use super::*;

/// A file with `nodes`, all roots that nobody has as a child. Meshes 0 `box`
/// and 1 `tet` are one triangle each, with its corner at the origin; `skins`
/// and mesh 2 `coat` are there if a node has a skin.
fn file(nodes: Value, animations: Value) -> String {
    file_of(nodes, animations, &[])
}

/// With `meshes`, one triangle each, instead, used or not. Accessor 5 holds
/// two places.
fn file_of(nodes: Value, animations: Value, meshes: &[String]) -> String {
    let mut bin: Vec<u8> = Vec::new();
    let (mut views, mut accs) = (Vec::new(), Vec::new());
    let mut acc = |raw: Vec<u8>, ty: &str, comp: u32, count: usize| {
        views.push(json!({"buffer":0,"byteOffset":bin.len(),"byteLength":raw.len()}));
        bin.extend(raw);
        accs.push(
            json!({"bufferView":views.len() - 1,"componentType":comp,"count":count,"type":ty}),
        );
        accs.len() - 1
    };
    let f = |v: &[f32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    let tri = acc(
        f(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]),
        "VEC3",
        5126,
        3,
    );
    let index = acc(
        [0u32, 1, 2].iter().flat_map(|x| x.to_le_bytes()).collect(),
        "SCALAR",
        5125,
        3,
    );
    let joints = acc(vec![0; 12], "VEC4", 5121, 3);
    let weights = acc(f(&[1.0, 0.0, 0.0, 0.0].repeat(3)), "VEC4", 5126, 3);
    let times = acc(f(&[0.0, 1.0]), "SCALAR", 5126, 2);
    let path = acc(f(&[0.0, 0.0, 0.0, 0.0, 5.0, 0.0]), "VEC3", 5126, 2);
    let mut d = json!({
        "asset": {"version": "2.0"}, "scene": 0,
        "meshes": [
            {"name":"box","primitives":[{"attributes":{"POSITION":tri},"indices":index}]},
            {"name":"tet","primitives":[{"attributes":{"POSITION":tri},"indices":index}]},
        ],
        "accessors": accs, "bufferViews": views,
        "buffers": [{"byteLength":bin.len(),"uri":format!("data:application/octet-stream;base64,{}", base64::encode(&bin))}],
    });
    let list = nodes.as_array().unwrap();
    let kids: Vec<u64> = list
        .iter()
        .flat_map(|n| n["children"].as_array().cloned().unwrap_or_default())
        .map(|c| c.as_u64().unwrap())
        .collect();
    d["scenes"] =
        json!([{"nodes":(0..list.len() as u64).filter(|i| !kids.contains(i)).collect::<Vec<_>>()}]);
    if let Some(hip) = list.iter().position(|n| n["name"] == "hip") {
        d["skins"] = json!([{"joints":[hip]}]);
        d["meshes"].as_array_mut().unwrap().push(json!({"name":"coat","primitives":[
            {"attributes":{"POSITION":tri,"JOINTS_0":joints,"WEIGHTS_0":weights},"indices":index}]}));
    }
    let moved: Vec<Value> = animations
        .as_array()
        .unwrap()
        .iter()
        .map(|n| json!({"sampler":0,"target":{"node":n,"path":"translation"}}))
        .collect();
    if !moved.is_empty() {
        d["animations"] =
            json!([{"name":"go","channels":moved,"samplers":[{"input":times,"output":path}]}]);
    }
    let mut nodes = nodes;
    if meshes.is_empty() {
        // (A mesh no node has would be an object too.)
        let used: Vec<u64> = (0..3)
            .filter(|m| nodes.as_array().unwrap().iter().any(|n| n["mesh"] == *m))
            .collect();
        for n in nodes.as_array_mut().unwrap() {
            if let Some(m) = n["mesh"].as_u64() {
                n["mesh"] = json!(used.iter().position(|u| *u == m));
            } else {
                n.as_object_mut().unwrap().remove("mesh");
            }
        }
        d["meshes"] = used
            .iter()
            .map(|&m| d["meshes"][m as usize].clone())
            .collect();
    } else {
        let all = meshes.iter().map(
            |m| json!({"name":m,"primitives":[{"attributes":{"POSITION":tri},"indices":index}]}),
        );
        d["meshes"] = all.collect();
    }
    d["nodes"] = nodes;
    base64::encode(d.to_string().as_bytes())
}

fn ok(s: &mut Session, cmd: Value) -> Value {
    let out: Value = serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap();
    assert_eq!(out["ok"], true, "{out}");
    out["result"].clone()
}

/// Every object: its name, and `x` of where it stands.
fn places(s: &Session) -> Vec<(String, i64)> {
    s.objects()
        .iter()
        .map(|o| {
            let m = o.world_mesh("test", u64::MAX).unwrap();
            // An empty stands at its transform.
            let x = m
                .bounding_box()
                .map_or(o.frame().decompose().0.translation[0], |b| b.min[0]);
            (o.name.clone(), x.round() as i64)
        })
        .collect()
}

/// Imports `nodes`; `want`, in any order: `name@x`.
#[track_caller]
fn check(nodes: Value, keep: bool, name: Option<&str>, want: &str) -> Session {
    let mut s = Session::new();
    import(&mut s, nodes.clone(), json!([]), keep, name);
    let mut now: Vec<String> = places(&s).iter().map(|(n, x)| format!("{n}@{x}")).collect();
    now.sort();
    let mut want: Vec<&str> = want.split(' ').collect();
    want.sort_unstable();
    assert_eq!(now, want, "{nodes} keep {keep}");
    s
}

fn import(s: &mut Session, nodes: Value, moving: Value, keep: bool, name: Option<&str>) -> Value {
    let mut c = json!({"op":"import_gltf","data":file(nodes, moving),"keep_nodes":keep});
    if let Some(n) = name {
        c["name"] = json!(n);
    }
    let r = ok(s, c);
    let mut said: Vec<&str> = r["created_objects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    let mut there: Vec<&str> = s.objects().iter().map(|o| o.name.as_str()).collect();
    said.sort_unstable();
    there.sort_unstable();
    assert_eq!(said, there, "created_objects");
    r
}

/// A node with a mesh, `x` from its parent.
fn mesh(name: &str, m: usize, x: i64) -> Value {
    json!({"name":name,"mesh":m,"translation":[x,0,0]})
}

/// `body` hangs below `prop`, `left` and `right` have its mesh too.
fn shared() -> Value {
    json!([
        mesh("lid", 1, 1),
        {"name":"body","mesh":0,"translation":[10,0,0],"children":[0]},
        {"name":"prop","translation":[100,0,0],"children":[1]},
        mesh("left", 0, -3),
        mesh("right", 0, -5),
    ])
}

#[test]
fn nodes_that_share_a_mesh_keep_their_names() {
    let all = "prop@100 body@110 lid@111 left@-3 right@-5";
    let mut s = check(shared(), true, None, all);
    // The command that found it: the object a name says is the one edited.
    ok(
        &mut s,
        json!({"op":"set_transform","object":"body","translate":[7,0,0],"space":"world"}),
    );
    let now = places(&s);
    assert!(
        now.contains(&("body".into(), 7)) && now.contains(&("left".into(), -3)),
        "{now:?}"
    );
    assert_eq!(
        s.object("lid").unwrap().node().unwrap().parent.as_deref(),
        Some("body")
    );
    // Without the tree, too.
    check(shared(), false, None, "body@110 lid@111 left@-3 right@-5");
    check(
        shared(),
        true,
        Some("set"),
        "set/prop@100 set/body@110 set/lid@111 set/left@-3 set/right@-5",
    );
    check(
        shared(),
        false,
        Some("set"),
        "set/body@110 set/lid@111 set/left@-3 set/right@-5",
    );
}

/// Whatever comes first in the file, and however deep.
#[test]
fn the_order_of_the_file_does_not_matter() {
    // Chain a > b > c and a root d, all with one mesh, written in any order.
    let at = [1i64, 10, 100, -7];
    let mut orders = Vec::new();
    for i in 0..256usize {
        let p: Vec<usize> = (0..4).map(|k| i >> (2 * k) & 3).collect();
        if (0..4).all(|x| p.contains(&x)) {
            orders.push(p);
        }
    }
    assert_eq!(orders.len(), 24);
    for p in orders {
        let mut nodes = vec![Value::Null; 4];
        for k in 0..4 {
            nodes[p[k]] = mesh(["a", "b", "c", "d"][k], 0, at[k]);
        }
        nodes[p[0]]["children"] = json!([p[1]]);
        nodes[p[1]]["children"] = json!([p[2]]);
        for keep in [true, false] {
            check(json!(nodes), keep, None, "a@1 b@11 c@111 d@-7");
        }
    }
}

#[test]
fn names_that_repeat_or_are_missing() {
    // The first in the file keeps the name, also below another node.
    let twice = json!([mesh("a", 0, 1), {"name":"up","translation":[10,0,0],"children":[0]}, mesh("a", 0, 2), mesh("a", 1, 3)]);
    check(twice.clone(), true, None, "up@10 a@11 a.1@2 a.2@3");
    check(twice, false, None, "a@11 a.1@2 a.2@3");
    // `a.1` is somebody's name: the second `a` does not get it.
    let dotted =
        json!([mesh("a", 0, 1), mesh("a", 0, 2), mesh("a.1", 1, 3), {"name":"e","children":[2]}]);
    check(dotted.clone(), true, None, "a@1 a.2@2 a.1@3 e@0");
    check(dotted, false, None, "a@1 a.2@2 a.1@3");
    // A node with a mesh before an empty of that name.
    check(
        json!([{"name":"a","translation":[1,0,0],"children":[1]}, mesh("a", 0, 1)]),
        true,
        None,
        "a@2 a.1@1",
    );
    // No name: the first as its mesh, but not in the place of a node that
    // is called so.
    let none = |m: usize, x: i64| json!({"mesh":m,"translation":[x,0,0]});
    let up = |k: usize| json!({"name":"up","children":[k]});
    check(
        json!([none(0, 1), none(0, 2), up(0)]),
        true,
        None,
        "box@1 node1@2 up@0",
    );
    check(
        json!([none(0, 1), none(0, 2), up(0)]),
        false,
        None,
        "box@1 box.1@2",
    );
    let steals = json!([none(0, 1), mesh("box", 1, 2), up(0)]);
    check(steals.clone(), true, None, "box.1@1 box@2 up@0");
    check(steals, false, None, "box.1@1 box@2");
    check(
        json!([none(0, 1), mesh("x", 0, 2), {"children":[0]}, {"name":"","translation":[4,0,0]}]),
        true,
        None,
        "box@1 x@2 node2@0 node@4",
    );
    // Names the session has are taken.
    let mut s = Session::new();
    import(&mut s, shared(), json!([]), true, None);
    ok(
        &mut s,
        json!({"op":"import_gltf","data":file(shared(), json!([]))}),
    );
    let n = places(&s);
    for want in [("body", 110), ("body.1", 110), ("left", -3), ("left.1", -3)] {
        assert!(n.contains(&(want.0.into(), want.1)), "{want:?}: {n:?}");
    }
}

#[test]
fn a_name_for_one_mesh() {
    // One object: it is called so. Its parent is not.
    check(json!([mesh("a", 0, 1)]), true, Some("hero"), "hero@1");
    check(
        json!([mesh("a", 0, 1), {"name":"up","children":[0]}]),
        true,
        Some("hero"),
        "hero@1 hero/up@0",
    );
    // One mesh, but several objects.
    let both = json!([mesh("a", 0, 1), mesh("b", 0, 2), {"name":"up","children":[0]}]);
    check(
        both.clone(),
        true,
        Some("hero"),
        "hero/a@1 hero/b@2 hero/up@0",
    );
    // Nothing would be called `hero`, so it may be there.
    let there = json!({"op":"create_primitive","kind":"cube","name":"hero"});
    let into = |nodes: &Value, name: &str| {
        let mut s = Session::new();
        ok(&mut s, there.clone());
        let c = json!({"op":"import_gltf","data":file(nodes.clone(), json!([])),"name":name});
        let out: Value = serde_json::from_str(&s.apply_json(&c.to_string())).unwrap();
        (out, places(&s).into_iter().map(|x| x.0).collect::<Vec<_>>())
    };
    let (out, names) = into(&both, "hero");
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(names, ["hero", "hero/a", "hero/b", "hero/up"]);
    let (out, names) = into(&json!([mesh("a", 0, 1)]), "hero");
    assert_eq!(
        (&out["error"]["code"], names.len()),
        (&json!("object_exists"), 1)
    );
    assert_eq!(into(&both, " ").0["error"]["field"], "name");
}

/// One node with a mesh and keys, and a mesh no node has: two objects.
#[test]
fn a_mesh_without_a_node_counts_as_an_object() {
    let mut s = Session::new();
    let data = file_of(
        json!([mesh("a", 0, 1)]),
        json!([0]),
        &["m".into(), "spare".into()],
    );
    ok(
        &mut s,
        json!({"op":"import_gltf","data":data,"name":"hero"}),
    );
    let names: Vec<&str> = s.objects().iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["hero/a", "hero/spare"]);
    // It keeps its name ahead of a node without a mesh.
    let nodes = json!([{"name":"spare","children":[1]}, mesh("a", 0, 1)]);
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"import_gltf","data":file_of(nodes, json!([]), &["m".into(), "spare".into()])}),
    );
    let names: Vec<&str> = s.objects().iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["a", "spare", "spare.1"]);
}

/// A set without a name is called as its node, not as its mesh.
#[test]
fn a_set_without_a_name() {
    let set = json!([{"mesh":0,"extensions":{"EXT_mesh_gpu_instancing":{"attributes":{"TRANSLATION":5}}}}]);
    check(set.clone(), true, None, "node0@0");
    // On the way its mesh has the mesh's name, so that another node without a
    // name gets the next one: as in 0.7.0, whatever the order of the two.
    let set = |name: Option<&str>| {
        let mut n = json!({"mesh":0,"translation":[1, 0, 0],"extensions":{"EXT_mesh_gpu_instancing":{"attributes":{"TRANSLATION":5}}}});
        if let Some(name) = name {
            n["name"] = json!(name);
        }
        n
    };
    let with = |nodes: Value, meshes: &[&str], name: Option<&str>, want: &str| {
        let meshes: Vec<String> = meshes.iter().map(|m| m.to_string()).collect();
        let data = file_of(nodes.clone(), json!([]), &meshes);
        #[cfg(feature = "replay-060")]
        {
            let [was, now] = both(&data, true, name);
            assert_eq!(was, now, "{nodes}");
        }
        let mut s = Session::new();
        let mut c = json!({"op":"import_gltf","data":data});
        if let Some(n) = name {
            c["name"] = json!(n);
        }
        ok(&mut s, c);
        let mut now: Vec<String> = places(&s).iter().map(|(n, x)| format!("{n}@{x}")).collect();
        now.sort();
        assert_eq!(now.join(" "), want, "{nodes}");
    };
    let other = json!({"mesh":1,"translation":[2, 0, 0]});
    let two = json!([set(None), other]);
    with(two.clone(), &["m", "m"], None, "m.1@2 node0@1");
    with(json!([other, set(None)]), &["m", "m"], None, "m@2 node1@1");
    // The other mesh is called as the set's node, or both are.
    with(two.clone(), &["m", "node0"], None, "node0.1@1 node0@2");
    with(two, &["node0", "node0"], None, "node0.1@2 node0@1");
    // An empty called as the set, which is not just `hero`: parents first.
    let empty = json!({"name":"c","translation":[3, 0, 0]});
    let up = json!([empty, set(Some("c"))]);
    with(up, &["m"], Some("hero"), "hero/c.1@1 hero/c@3");
    let down = json!([set(Some("c")), empty]);
    with(down, &["m"], Some("hero"), "hero/c.1@3 hero/c@1");
    // A node and a mesh called nothing.
    let blank = json!([{"mesh":0,"name":"","translation":[1, 0, 0]}]);
    with(blank, &["m", ""], None, "object.1@0 object@1");
}

/// A made-up name does not take that of a node, not even for the only mesh.
#[test]
fn the_only_mesh_leaves_a_node_its_name() {
    let nodes = json!([{"mesh":0,"translation":[1, 0, 0]}, {"name":"box","children":[0]}]);
    check(nodes.clone(), true, None, "box.1@1 box@0");
    check(nodes, true, Some("hero"), "hero@1 hero/box@0");
    // Nor does a mesh no node has.
    let nodes = json!([{"name":"object","translation":[3, 0, 0],"children":[1]}, mesh("a", 0, 1)]);
    let data = file_of(nodes, json!([]), &["m".into(), String::new()]);
    let mut s = Session::new();
    ok(&mut s, json!({"op":"import_gltf","data":data}));
    let mut now = places(&s);
    now.sort();
    let want = [("a", 4), ("object", 3), ("object.1", 0)];
    assert_eq!(now, want.map(|(n, x)| (n.to_string(), x)));
}

/// The reply names the only object also where that is a set called otherwise
/// than its mesh.
#[test]
fn the_reply_names_a_set() {
    let set = json!([
        {"mesh":0,"extensions":{"EXT_mesh_gpu_instancing":{"attributes":{"TRANSLATION":5}}}},
        {"name":"up","children":[0]},
    ]);
    for (name, want) in [(None, "node0"), (Some("hero"), "hero/node0")] {
        // The mesh is called as the set's node: that costs it no name.
        for mesh in ["m", "node0"] {
            let mut s = Session::new();
            let data = file_of(set.clone(), json!([]), &[mesh.into()]);
            let mut c = json!({"op":"import_gltf","data":data});
            if let Some(n) = name {
                c["name"] = json!(n);
            }
            let r = ok(&mut s, c);
            assert_eq!(r["object"], want, "{mesh}: {r}");
            assert_eq!(r["counts"]["faces"], 2, "{mesh}: {r}");
        }
    }
}

/// The node that brought the mesh is scaled to nothing: the others stay, and
/// its name does not go to one of them.
#[test]
fn the_first_node_with_a_mesh_is_left_out() {
    let gone = json!([{"name":"a","mesh":0,"scale":[0,0,0]}, mesh("b", 0, 1), mesh("c", 0, 2), {"name":"up","children":[1]}]);
    check(gone, true, None, "b@1 c@2 up@0");
}

#[test]
fn sets_of_copies_keep_their_names() {
    // As the exporter writes one: a marked node with a child per copy.
    let set = json!([
        mesh("rocks.0", 0, 1), mesh("rocks.1", 0, 2),
        {"name":"rocks","children":[0, 1],"extras":{"meshforge_instances":"rocks"}},
        mesh("stone", 0, 9),
    ]);
    let s = check(set.clone(), true, None, "rocks@1 stone@9");
    assert!(s.object("rocks").unwrap().shared().is_some());
    let mut s = Session::new();
    let alone = json!([set[0], set[1], set[2]]);
    let r = import(&mut s, alone, json!([2]), true, Some("pile"));
    assert_eq!(r["object"], "pile");
    assert!(matches!(&s.actions[0].channels[0].target, NamedTarget::Object(o) if o == "pile"));
}

#[test]
fn skins_and_keys_go_to_the_named_node() {
    // Two skinned nodes with one mesh, listed after the root that has it.
    let skinned = json!([
        {"name":"shirt","mesh":2,"skin":0}, {"name":"hip"}, mesh("lid", 1, 3), {"name":"up","children":[2]},
        {"name":"coat","mesh":2,"skin":0},
    ]);
    let s = check(skinned.clone(), true, None, "shirt@0 coat@0 lid@3 up@0");
    for n in ["shirt", "coat"] {
        assert!(s.object(n).unwrap().skeleton.is_some(), "{n}");
    }
    assert!(s.object("lid").unwrap().skeleton.is_none());
    check(skinned, false, None, "shirt@0 coat@0 lid@3");
    // Keys on nodes whose mesh others have too.
    for moving in [vec![1], vec![3], vec![4], vec![1, 3, 4], vec![4, 3]] {
        let mut s = Session::new();
        let mut nodes = shared();
        // (Keys of a node below another that moves are not read.)
        nodes[2]["translation"] = json!([100, 0, 0]);
        import(&mut s, nodes, json!(moving), true, None);
        let to: Vec<&str> = s.actions[0]
            .channels
            .iter()
            .map(|c| match &c.target {
                NamedTarget::Object(o) => o.as_str(),
                _ => panic!("not an object"),
            })
            .collect();
        let names = ["lid", "body", "prop", "left", "right"];
        let want: Vec<&str> = moving.iter().map(|&i| names[i]).collect();
        assert_eq!(to, want);
        let mut now = places(&s);
        now.sort();
        let want = [
            ("body", 110),
            ("left", -3),
            ("lid", 111),
            ("prop", 100),
            ("right", -5),
        ];
        assert_eq!(now, want.map(|(n, x)| (n.to_string(), x)));
    }
}

/// Any tree: the first node of a name has it (nodes with a mesh first), and
/// no node goes missing.
#[test]
fn every_name_is_kept_in_random_files() {
    let mut seed = 9u32;
    let mut rnd = |n: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as usize % n
    };
    for round in 0..600 {
        let n = 1 + rnd(9);
        // A parent comes earlier in a shuffled order, so there is no cycle.
        let mut order: Vec<usize> = (0..n).collect();
        for i in (1..n).rev() {
            order.swap(i, rnd(i + 1));
        }
        let mut nodes = vec![json!({}); n];
        let mut world = vec![0i64; n];
        for (i, &k) in order.iter().enumerate() {
            let x = 1 + rnd(1000) as i64;
            nodes[k]["translation"] = json!([x, 0, 0]);
            world[k] = x;
            if i > 0 && rnd(2) == 0 {
                let p = order[rnd(i)];
                world[k] += world[p];
                if nodes[p]["children"].is_null() {
                    nodes[p]["children"] = json!([]);
                }
                nodes[p]["children"].as_array_mut().unwrap().push(json!(k));
            }
            if rnd(4) > 0 {
                nodes[k]["mesh"] = json!(rnd(2));
            }
            let names = ["a", "b", "a.1", "box", "node1", "tet", "c", "object"];
            if let Some(name) = names.get(rnd(10)) {
                nodes[k]["name"] = json!(name);
            }
        }
        if nodes.iter().all(|x| x["mesh"].is_null()) {
            continue;
        }
        for keep in [true, false] {
            let mut s = Session::new();
            import(&mut s, json!(nodes), json!([]), keep, None);
            let now = places(&s);
            // Without a tree in the file an empty root is not read.
            let empties = keep && s.objects().iter().any(|o| o.node().is_some());
            let there: Vec<usize> = (0..n)
                .filter(|&k| empties || !nodes[k]["mesh"].is_null())
                .collect();
            let mut at: Vec<i64> = there.iter().map(|&k| world[k]).collect();
            let mut got: Vec<i64> = now.iter().map(|x| x.1).collect();
            at.sort_unstable();
            got.sort_unstable();
            assert_eq!(got, at, "round {round} keep {keep} {nodes:?}");
            for name in ["a", "b", "a.1", "box", "node1", "tet", "c", "object"] {
                let called = |k: &&usize| nodes[**k]["name"] == name;
                let first = there
                    .iter()
                    .filter(called)
                    .find(|&&k| !nodes[k]["mesh"].is_null());
                // (Empties among themselves go parents first, not by number.)
                let may: Vec<i64> = match first {
                    Some(&k) => vec![world[k]],
                    None => there.iter().filter(called).map(|&k| world[k]).collect(),
                };
                if may.is_empty() {
                    continue;
                }
                let x = now.iter().find(|x| x.0 == name).map(|x| x.1);
                assert!(
                    x.is_some_and(|x| may.contains(&x)),
                    "round {round} keep {keep} {name}: {x:?} {may:?} {nodes:?}"
                );
            }
        }
    }
}

/// Places of all objects, in order, after an import by the rules of 0.7.0 or
/// today's.
#[cfg(feature = "replay-060")]
fn both(data: &str, keep: bool, name: Option<&str>) -> [Vec<(String, i64)>; 2] {
    [true, false].map(|old| {
        let mut s = Session::new();
        s.set_replay_070(old);
        let mut c = json!({"op":"import_gltf","data":data,"keep_nodes":keep});
        if let Some(n) = name {
            c["name"] = json!(n);
        }
        ok(&mut s, c);
        places(&s)
    })
}

/// Where no nodes share a mesh nothing has changed, the order of the objects
/// included. (The names here cannot clash with made-up ones, and a set's is
/// its own: see the changelog of 0.8.0 for what is left out.)
#[cfg(feature = "replay-060")]
#[test]
fn files_without_shared_meshes_keep_the_names_of_070() {
    let mut seed = 5u32;
    let mut rnd = |n: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as usize % n
    };
    let pool = ["a", "b", "c", "wheel"];
    let mut trees = 0;
    for round in 0..1500 {
        let n = 1 + rnd(6);
        let mut order: Vec<usize> = (0..n).collect();
        for i in (1..n).rev() {
            order.swap(i, rnd(i + 1));
        }
        let mut nodes = vec![json!({}); n];
        let (mut meshes, mut moving) = (Vec::new(), Vec::new());
        for (i, &k) in order.iter().enumerate() {
            nodes[k]["translation"] = json!([1 + rnd(1000), 0, 0]);
            if i > 0 && rnd(2) == 0 {
                let p = order[rnd(i)];
                if nodes[p]["children"].is_null() {
                    nodes[p]["children"] = json!([]);
                }
                nodes[p]["children"].as_array_mut().unwrap().push(json!(k));
            }
            if rnd(4) > 0 {
                nodes[k]["name"] = json!(pool[rnd(4)]);
            }
            if rnd(3) > 0 {
                nodes[k]["mesh"] = json!(meshes.len());
                meshes.push(format!("m{}", rnd(3)));
                match rnd(8) {
                    0 => {
                        nodes[k]["extensions"] =
                            json!({"EXT_mesh_gpu_instancing":{"attributes":{"TRANSLATION":5}}});
                        if !nodes[k]["name"].is_null() {
                            nodes[k]["name"] = json!(format!("set{k}"));
                        }
                    }
                    1 => moving.push(k),
                    2 => nodes[k]["scale"] = json!([0, 0, 0]),
                    _ => {}
                }
            }
        }
        if meshes.is_empty() || rnd(4) == 0 {
            meshes.push(pool[rnd(4)].into());
        }
        let data = file_of(json!(nodes), json!(moving), &meshes);
        let keep = rnd(4) > 0;
        let name = (rnd(3) == 0).then_some("hero");
        // (An import that leaves nothing is refused by both.)
        let nothing = nodes
            .iter()
            .all(|x| !x["scale"].is_null() && !x["extensions"].is_null());
        if nothing {
            continue;
        }
        let [was, now] = both(&data, keep, name);
        assert_eq!(
            was, now,
            "round {round} keep {keep} {name:?} {meshes:?} {nodes:?}"
        );
        trees += usize::from(keep && was.len() > 1);
    }
    assert!(trees > 500, "{trees}");
}

/// What 0.7.0 made of it, for its logs.
#[cfg(feature = "replay-060")]
#[test]
fn logs_of_070_get_its_names() {
    let mut s = Session::new();
    s.set_replay_070(true);
    ok(
        &mut s,
        json!({"op":"import_gltf","data":file(shared(), json!([]))}),
    );
    let mut now = places(&s);
    now.sort();
    let was = [
        ("body", -3),
        ("body.1", 110),
        ("lid", 111),
        ("prop", 100),
        ("right", -5),
    ];
    assert_eq!(now, was.map(|(n, x)| (n.to_string(), x)));
    s.set_replay_070(false);
    ok(
        &mut s,
        json!({"op":"import_gltf","data":file(shared(), json!([])),"name":"new"}),
    );
    assert!(places(&s).contains(&("new/body".into(), 110)));
}
