use serde_json::json;

use super::{
    compose, excel, package::Package, ppt, render::RenderRuntime, templates,
    test_fixture::write_workbook,
};

#[test]
fn relative_shared_formula_preserves_literals_named_ranges_and_absolute_coordinates() {
    assert_eq!(
        excel::translate_formula(
            r#"SUM(B2,$B2,B$2,$B$2,'C4'!C4,LOG10(A3),"A1",Table1[A1])"#,
            1,
            2
        ),
        r#"SUM(D3,$B3,D$2,$B$2,'C4'!E5,LOG10(C4),"A1",Table1[A1])"#
    );
}

#[test]
fn workbook_reads_sparse_columns_and_keeps_styles_in_atomic_edits() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("original.xlsx");
    let dst = dir.path().join("updated.xlsx");
    write_workbook(&src)?;
    let digest = excel::summarize_workbook(&src)?;
    assert_eq!(digest.sheets.len(), 2);
    assert!(
        digest.sheets[0]
            .samples
            .iter()
            .any(|c| c.cell == "E2" && c.col == 5)
    );
    assert_eq!(digest.defined_names["Revenue"], "Q4!$B$3:$B$5");
    let inspect = excel::inspect(&src, &json!({"sheet":1,"range":"A1:D6"}))?;
    let total = inspect["sheet"]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["cell"] == "B6")
        .unwrap();
    assert_eq!(total["value"], "60");
    assert_eq!(total["formula"], "=SUM(B3:B5)");
    assert!(inspect["markdown"].as_str().unwrap().contains("60"));
    assert_eq!(inspect["merges"], json!(["A1:D1"]));
    excel::patch(
        &src,
        &dst,
        &json!({"cells":[{"sheet":"Q4","cell":"B3","value":100},{"sheet":1,"cell":"F10","formula":"=B3*2"}]}),
    )?;
    let mut original = Package::open(&src)?;
    let mut updated = Package::open(&dst)?;
    assert_eq!(
        original.get("xl/styles.xml")?,
        updated.get("xl/styles.xml")?
    );
    let sheet = updated.xml("xl/worksheets/sheet1.xml")?;
    assert_eq!(
        sheet
            .child("cols")
            .unwrap()
            .child("col")
            .unwrap()
            .attr("width")
            .as_deref(),
        Some("30")
    );
    assert_eq!(
        sheet.descendants("mergeCell")[0].attr("ref").as_deref(),
        Some("A1:D1")
    );
    let cells = sheet.descendants("c");
    assert_eq!(
        cells
            .iter()
            .find(|c| c.attr("r").as_deref() == Some("B3"))
            .unwrap()
            .attr("s")
            .as_deref(),
        Some("3")
    );
    assert!(
        cells
            .iter()
            .filter(|c| c.child("f").is_some())
            .all(|c| c.child("v").is_none())
    );
    assert!(
        updated
            .xml("xl/worksheets/sheet2.xml")?
            .descendants("v")
            .is_empty()
    );
    assert_eq!(
        updated
            .xml("xl/workbook.xml")?
            .child("calcPr")
            .unwrap()
            .attr("fullCalcOnLoad")
            .as_deref(),
        Some("1")
    );
    let before = excel::inspect(&dst, &json!({"sheet":2}))?;
    assert!(
        before["sheet"]["cells"]
            .as_array()
            .unwrap()
            .iter()
            .any(|cell| cell["cell"] == "D5" && cell["formula"] == "=Q4!B7*2")
    );
    excel::patch(
        &dst,
        &dst,
        &json!({"cells":[{"sheet":2,"cell":"D4","value":0}]}),
    )?;
    let after = excel::inspect(&dst, &json!({"sheet":2}))?;
    assert!(
        after["sheet"]["cells"]
            .as_array()
            .unwrap()
            .iter()
            .any(|cell| cell["cell"] == "D5" && cell["formula"] == "=Q4!B7*2")
    );
    excel::clone_sheet(
        &dst,
        &dst,
        &json!({"source_sheet":"Q4","new_sheet":"Forecast"}),
    )?;
    assert_eq!(excel::summarize_workbook(&dst)?.sheets[2].name, "Forecast");
    let unchanged = std::fs::read(&dst)?;
    assert!(excel::patch(&dst, &dst, &json!({"cells":[{"sheet":"Forecast","cell":"B3","value":25},{"sheet":1,"cell":"B0","value":0}]})).is_err());
    assert_eq!(std::fs::read(&dst)?, unchanged);
    Ok(())
}

#[test]
fn template_composition_uses_native_layouts_notes_chart_and_table() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    templates::seed(dir.path())?;
    let template = templates::source(dir.path(), "corporate_cobalt", None).unwrap();
    let dest = dir.path().join("overview.pptx");
    compose::compose(
        &template,
        &dest,
        &json!({"slides":[
            {"layout":"cover","title":"{{PROJECT_NAME}}","subtitle":"经营复盘","notes":"Speaker notes"},
            {"layout":"kpi_metrics","title":"Revenue rose","metrics":[{"label":"Quarter","value":"¥1,280万","description":"营业收入"}]},
            {"layout":"data_table","title":"Data","table":{"headers":["Name","Value"],"rows":[["Q1",45]]}},
            {"layout":"native_chart","title":"Growth","chart":{"kind":"bar","title":"Revenue","categories":["Q1","Q2"],"series":[{"name":"Actual","values":[30,45]}]}},
            {"layout":"closing","title":"Next quarter"}
        ]}),
        Some("corporate_cobalt"),
    )?;
    let report = ppt::summarize_presentation(&dest)?;
    assert_eq!(report.aspect_ratio, 16.0 / 9.0);
    assert_eq!(report.slides.len(), 5);
    assert_eq!(report.layouts.len(), 11);
    assert_eq!(report.slides[0].notes, "Speaker notes");
    assert!(
        report.slides[2]
            .shapes
            .iter()
            .any(|s| s.table.get(1).is_some_and(|row| row == &["Q1", "45"]))
    );
    assert!(
        report.slides[3]
            .shapes
            .iter()
            .any(|s| s.chart_title.as_deref() == Some("Revenue"))
    );
    let original = Package::open(&dest)?.xml("ppt/slides/slide1.xml")?;
    let styles = original.descendants("rPr")[0].bytes()?;
    ppt::patch(
        &dest,
        &dest,
        &json!({"replace_tokens":{"{{PROJECT_NAME}}":"Project North"},"shapes":[{"slide_number":2,"shape_id":2,"text":"长".repeat(800)}],"clone_slide":1,"delete_slide":5,"reorder_slides":[2,1,3,4,5]}),
    )?;
    let report = ppt::summarize_presentation(&dest)?;
    assert_eq!(report.slides[1].notes, "Speaker notes");
    assert!(
        report.slides[2]
            .layout_warnings
            .iter()
            .any(|w| w.contains("overflow_risk"))
    );
    let updated = Package::open(&dest)?.xml("ppt/slides/slide1.xml")?;
    assert_eq!(updated.descendants("rPr")[0].bytes()?, styles);
    let bytes = String::from_utf8(updated.bytes()?)?;
    assert!(
        bytes.contains("Project North") && bytes.contains("Inter") && bytes.contains("PingFang SC")
    );
    Ok(())
}

#[tokio::test]
async fn real_render_and_fallback() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    templates::seed(dir.path())?;
    let template = templates::source(dir.path(), "sand_editorial", None).unwrap();
    let dest = dir.path().join("preview.pptx");
    compose::compose(
        &template,
        &dest,
        &json!({"slides":[{"layout":"cover","title":"经营汇报","subtitle":"Office preview"}]}),
        Some("sand_editorial"),
    )?;
    let output = dir.path().join("renders");
    assert!(
        RenderRuntime::default()
            .render(&dest, &output, &[], 144)
            .await
            .is_err()
    );
    assert_eq!(
        ppt::summarize_presentation(&dest)?.slides[0].title,
        "经营汇报"
    );
    let runtime = RenderRuntime::discover();
    if runtime.soffice.is_some() && (runtime.pdftoppm.is_some() || runtime.python.is_some()) {
        let frames = runtime.render(&dest, &output, &[], 144).await?;
        assert_eq!(frames.len(), 1);
        assert!(frames[0].width >= 1700 && frames[0].height >= 1000);
        let cached = dir.path().join("cached");
        let png = runtime.cached_slide(&dest, &cached, 1).await?;
        assert_eq!(runtime.cached_slide(&dest, &cached, 1).await?, png);
        assert!(super::render::read_frame(&png, 1).is_ok());
    }
    Ok(())
}
